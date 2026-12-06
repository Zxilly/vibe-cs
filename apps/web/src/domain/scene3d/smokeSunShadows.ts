import { Box3, DataArrayTexture, Frustum, LinearFilter, MathUtils, Matrix4, RGFormat, Vector3, Vector4,
  type Camera, type Scene } from 'three';
import {
  Break, Continue, Fn, If, Loop, clamp, dot, float, int, min, texture, uniform, uniformArray, vec2, vec3,
} from 'three/tsl';
import type { Node, TextureNode, UniformArrayNode, UniformNode } from 'three/webgpu';

import type { SmokeFieldFrame } from './smokeField';
import { SMOKE_CELL, SMOKE_EDGE, type SmokeVoxelRuns } from './smokeGrid';
import type { Point3 } from './sceneMath';
import type { SmokeVolume } from './smokeVolume';

const SMOKE_SUN_SHADOW_CONFIG = {
  atlas: {
    tileEdge: 48,
    channels: 2,
    tileBytes: 48 ** 2 * 2,
    maxCasters: 16,
    recentProjections: 64,
  },
  projection: {
    cornerEdge: SMOKE_EDGE + 1,
    cornerPlane: (SMOKE_EDGE + 1) ** 2,
    coreHitDensity: 0.025,
    blockerTapCount: 4,
    blockerSampleStep: 1.5,
    blockerDepthBias: 5 / SMOKE_CELL,
    densityGain: 6,
    maxByteValue: 255,
    verticalSunDotThreshold: 0.99,
  },
  ranking: {
    capFadeMargin: 0.25,
    visibilityFade: 4 * SMOKE_CELL,
    distanceScaleSq: (8 * SMOKE_CELL) ** 2,
    offscreenBaseWeight: 0.25,
    inViewBonusWeight: 0.75,
  },
  shader: {
    /** Expected coverage of the depth pass's uniform stochastic discard at full fade weight. */
    discardThreshold: 0.425,
    blockedSlope: 20.0,
    blockedOffset: 8.5,
    aheadSoftness: 8.0,
    coverageLimit: 0.95,
  },
} as const;

const { tileEdge: TILE_EDGE, tileBytes: TILE_BYTES, recentProjections: RECENT_PROJECTIONS, maxCasters: MAX_CASTERS } =
  SMOKE_SUN_SHADOW_CONFIG.atlas;
const { cornerEdge: CORNER_EDGE, cornerPlane: CORNER_PLANE } = SMOKE_SUN_SHADOW_CONFIG.projection;

interface ShadowProjection {
  readonly minimum: Point3;
  readonly inverseSpan: Point3;
}

interface ShadowTile extends ShadowProjection {
  readonly id: string;
  readonly field: SmokeFieldFrame;
}

interface Caster {
  readonly id: string;
  readonly volume: SmokeVolume;
}

interface CachedProjection extends ShadowProjection {
  readonly core: WeakRef<SmokeVoxelRuns>;
  readonly expanded: WeakRef<SmokeVoxelRuns>;
  readonly pixels: Uint8Array;
}

const toByte = (value: number) => Math.round(Math.min(1, Math.max(0, value)) * SMOKE_SUN_SHADOW_CONFIG.projection.maxByteValue);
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
  return mix(front, back, fz) / SMOKE_SUN_SHADOW_CONFIG.projection.maxByteValue;
}

/** Fractional journal voxels need scalar storage until the final atlas encode. */
function writeBlendedGrid(grid: Float64Array, runs: SmokeVoxelRuns): void {
  grid.fill(0);
  for (const [start, count, density] of runs) grid.fill(density, start, start + count);
}

function sampleBlendedDensity(grid: Float64Array, x: number, y: number, z: number): number {
  const sx = x - 0.5, sy = y - 0.5, sz = z - 0.5;
  const ix = Math.floor(sx), iy = Math.floor(sy), iz = Math.floor(sz);
  const clamp = (cell: number) => Math.max(0, Math.min(SMOKE_EDGE - 1, cell));
  const x0 = clamp(ix), x1 = clamp(ix + 1), fx = sx - ix, fy = sy - iy;
  const y0 = clamp(iy) * SMOKE_EDGE, y1 = clamp(iy + 1) * SMOKE_EDGE;
  const z0 = clamp(iz) * SMOKE_EDGE ** 2, z1 = clamp(iz + 1) * SMOKE_EDGE ** 2;
  const front = mix(mix(grid[z0 + y0 + x0]!, grid[z0 + y0 + x1]!, fx),
    mix(grid[z0 + y1 + x0]!, grid[z0 + y1 + x1]!, fx), fy);
  const back = mix(mix(grid[z1 + y0 + x0]!, grid[z1 + y0 + x1]!, fx),
    mix(grid[z1 + y1 + x0]!, grid[z1 + y1 + x1]!, fx), fy);
  return mix(front, back, sz - iz) / SMOKE_SUN_SHADOW_CONFIG.projection.maxByteValue;
}

function fitShadowBounds(runs: SmokeVoxelRuns, basis: readonly [Vector3, Vector3, Vector3]) {
  const minimum: [number, number, number] = [Infinity, Infinity, Infinity];
  const maximum = [-Infinity, -Infinity, -Infinity];
  const midpoint = (SMOKE_EDGE - 1) / 2;
  let minX: number = SMOKE_EDGE, minY: number = SMOKE_EDGE, minZ: number = SMOKE_EDGE;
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
  blendedCore: Float64Array, blendedExpanded: Float64Array,
  basis: readonly [Vector3, Vector3, Vector3], pixels: Uint8Array, layer: number,
): ShadowProjection {
  const [u, v, sun] = basis;
  const { x: sunX, y: sunY, z: sunZ } = sun;
  const bounds = fitShadowBounds(field.core, basis);
  const { minimum, maximum, minX, minY, minZ, maxX, maxY, maxZ } = bounds;
  const endpoint = volume.shadowChannel;
  const sameChannels = field.expanded === field.core;
  let sampleCore: (x: number, y: number, z: number) => number;
  let sampleExpanded: typeof sampleCore;
  if (endpoint === null) {
    writeBlendedGrid(blendedCore, field.core);
    if (!sameChannels) writeBlendedGrid(blendedExpanded, field.expanded);
    sampleCore = (x, y, z) => sampleBlendedDensity(blendedCore, x, y, z);
    sampleExpanded = sameChannels ? sampleCore : (x, y, z) => sampleBlendedDensity(blendedExpanded, x, y, z);
  } else {
    const history = volume.densityTexture.image.data as Uint8Array;
    writeCornerGrid(history, endpoint + 2, core, bounds);
    if (!sameChannels) writeCornerGrid(history, endpoint, expanded, bounds);
    sampleCore = (x, y, z) => sampleDensity(core, x, y, z);
    sampleExpanded = sameChannels ? sampleCore : (x, y, z) => sampleDensity(expanded, x, y, z);
  }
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
      const { coreHitDensity, blockerTapCount, blockerSampleStep, blockerDepthBias, densityGain } = SMOKE_SUN_SHADOW_CONFIG.projection;
      // The native depth pass traverses from the sun to the first core hit.
      while (depth > entry) {
        if (sampleCore(originX + sunX * depth, originY + sunY * depth, originZ + sunZ * depth)
          > coreHitDensity) break;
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
      for (let tap = 0; tap < blockerTapCount; tap++) {
        const at = depth - tap * blockerSampleStep;
        if (at < entry) break;
        density += sampleExpanded(originX + sunX * at, originY + sunY * at, originZ + sunZ * at);
      }
      const pixel = planeStart + SMOKE_SUN_SHADOW_CONFIG.atlas.channels * (x + TILE_EDGE * y);
      const weight = Math.min(1, densityGain * density);
      pixels[pixel] = toByte(weight);
      // Premultiply depth so empty texels do not pull the filtered blocker forward.
      pixels[pixel + 1] = toByte(weight * Math.min(1, (depth + blockerDepthBias - startDepth) / depthSpan));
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
  private readonly blendedCore = new Float64Array(SMOKE_EDGE ** 3);
  private readonly blendedExpanded = new Float64Array(SMOKE_EDGE ** 3);
  private readonly tiles = Array<ShadowTile | null>(MAX_CASTERS).fill(null);
  private recentProjections = new WeakMap<SmokeVoxelRuns, CachedProjection>();
  private readonly recentSlots: CachedProjection[] = [];
  private nextProjectionSlot = 0;
  private readonly u = new Vector3();
  private readonly v = new Vector3();
  private readonly sun = new Vector3();
  private readonly sourcePosition = new Vector3();
  private readonly basis = [this.u, this.v, this.sun] as const;
  private readonly frustum = new Frustum();
  private readonly viewProjection = new Matrix4();
  private readonly eye = new Vector3();
  private readonly bounds = new Box3();
  private readonly point = new Vector3();
  private readonly casters: Caster[] = [];
  private readonly fallbackAtlas: DataArrayTexture;
  private readonly rectVectors = Array.from({ length: MAX_CASTERS }, () => new Vector4());
  private readonly depthVectors = Array.from({ length: MAX_CASTERS }, () => new Vector4());
  private renderScene: Scene | null = null;
  private detachFromScene: (() => void) | undefined;

  readonly uniforms: SmokeSunShadowUniforms;

  constructor() {
    const fallback = new DataArrayTexture(new Uint8Array(2), 1, 1, 1);
    fallback.format = RGFormat;
    fallback.minFilter = fallback.magFilter = LinearFilter;
    fallback.needsUpdate = true;
    this.fallbackAtlas = fallback;
    this.uniforms = {
      smokeShadowAtlas: { value: null as DataArrayTexture | null },
      smokeShadowCount: uniform(0, 'int'),
      smokeShadowU: uniform(this.u),
      smokeShadowV: uniform(this.v),
      smokeShadowSun: uniform(this.sun),
      smokeShadowRects: { value: new Float32Array(MAX_CASTERS * 4) },
      smokeShadowDepths: { value: new Float32Array(MAX_CASTERS * 4) },
      tslAtlas: texture(fallback),
      tslRects: uniformArray(this.rectVectors, 'vec4'),
      tslDepths: uniformArray(this.depthVectors, 'vec4'),
    };
  }

  setSun(direction: Point3 | null): void {
    this.uniforms.smokeShadowCount.value = 0;
    this.setRenderScene(null);
    this.casters.length = 0;
    this.tiles.fill(null);
    this.recentProjections = new WeakMap();
    this.recentSlots.length = 0;
    this.nextProjectionSlot = 0;
    if (direction === null) {
      this.sun.set(0, 0, 0);
      return;
    }
    this.sun.fromArray(direction).normalize();
    const vertical = Math.abs(this.sun.z) > SMOKE_SUN_SHADOW_CONFIG.projection.verticalSunDotThreshold;
    this.u.set(vertical ? 1 : 0, 0, vertical ? 0 : 1).cross(this.sun).normalize();
    this.v.crossVectors(this.sun, this.u).normalize();
  }

  update(volumes: ReadonlyMap<string, SmokeVolume>): void {
    this.casters.length = 0;
    const lit = this.sun.lengthSq() > 0;
    for (const [id, volume] of volumes) {
      volume.replayId = id;
      if (lit && volume.object.visible && volume.hasShadowField) this.casters.push({ id, volume });
    }
    if (!lit) return;

    // An over-budget frame needs the current camera before the map's opaque
    // pass. On paused playback this hook also runs for camera-only movement.
    let scene: Scene | null = null;
    if (this.casters.length > MAX_CASTERS) {
      let root = this.casters[0]!.volume.object;
      while (root.parent !== null) root = root.parent;
      // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- three.js isScene flag identifies the Scene root
      if ((root as Scene).isScene) scene = root as Scene;
    }
    this.setRenderScene(scene);
    if (scene === null) this.projectCasters();
  }

  private setRenderScene(scene: Scene | null): void {
    if (scene === this.renderScene) return;
    this.detachFromScene?.();
    this.detachFromScene = undefined;
    this.renderScene = scene;
    if (scene === null) return;
    // oxlint-disable-next-line typescript/unbound-method -- kept unbound so detach restores the exact original hook; it is called with apply(scene)
    const before = scene.onBeforeRender;
    const render: Scene['onBeforeRender'] = (...args) => {
      before.apply(scene, args);
      const [, , camera] = args;
      this.projectCasters(camera);
    };
    scene.onBeforeRender = render;
    this.detachFromScene = () => {
      if (scene.onBeforeRender === render) scene.onBeforeRender = before;
    };
  }

  private casterScore(volume: SmokeVolume, camera: Camera | undefined): number {
    const density = volume.opacity ** 2 * volume.shadowDensity;
    if (camera === undefined) return density;
    const { min, max } = volume.depthBounds(this.bounds);
    let visibility = Infinity;
    for (const plane of this.frustum.planes) {
      const { x, y, z } = plane.normal;
      const support = this.point.set(x < 0 ? min.x : max.x, y < 0 ? min.y : max.y, z < 0 ? min.z : max.z);
      visibility = Math.min(visibility, plane.distanceToPoint(support));
    }
    const { visibilityFade, distanceScaleSq, offscreenBaseWeight, inViewBonusWeight } = SMOKE_SUN_SHADOW_CONFIG.ranking;
    // Offscreen smoke can still cast into the view. Weight its edge smoothly
    // as the camera moves and favor nearby optical mass.
    const inView = MathUtils.smoothstep(visibility, -visibilityFade, visibilityFade);
    const distance = this.point.setFromMatrixPosition(volume.object.matrixWorld).distanceToSquared(this.eye);
    return density * (offscreenBaseWeight + inViewBonusWeight * inView) / (1 + distance / distanceScaleSq);
  }

  private projectCasters(camera?: Camera): void {
    let selected: readonly Caster[] = this.casters;
    let weights: ReadonlyMap<string, number> | undefined;
    if (selected.length > MAX_CASTERS) {
      if (camera !== undefined) {
        this.frustum.setFromProjectionMatrix(this.viewProjection.multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse));
        this.eye.setFromMatrixPosition(camera.matrixWorld);
      }
      const ranked = selected.map(caster => ({ ...caster, score: this.casterScore(caster.volume, camera) }));
      ranked.sort((a, b) => b.score - a.score || (a.id > b.id ? -1 : Number(a.id < b.id)));
      const cutoff = ranked[MAX_CASTERS]!.score;
      const top = ranked.slice(0, MAX_CASTERS);
      // Every cloud tied at the boundary must reach zero before it can be
      // evicted. This also covers multi-way ties and reverse seeks.
      const capWeights = new Map(top.map(({ id, score }) => [id,
        cutoff > 0 ? MathUtils.smoothstep(score, cutoff, cutoff * (1 + SMOKE_SUN_SHADOW_CONFIG.ranking.capFadeMargin)) : 1]));
      weights = capWeights;
      selected = camera === undefined ? selected.filter(({ id }) => capWeights.has(id)) : top;
    }
    const uniforms = this.uniforms;
    let count = 0;
    let changed = false;
    const live = new Set(selected.map(caster => caster.id));
    for (let layer = 0; layer < MAX_CASTERS; layer += 1) {
      const tile = this.tiles[layer];
      if (tile && !live.has(tile.id)) this.tiles[layer] = null;
    }
    for (const { id, volume } of selected) {
      const field = volume.shadowField!;
      let layer = this.tiles.findIndex((tile) => tile?.id === id);
      if (layer === -1) layer = this.tiles.indexOf(null);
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
      const rectX = this.u.dot(source) + minimum[0];
      const rectY = this.v.dot(source) + minimum[1];
      rects[at] = rectX;
      rects[at + 1] = rectY;
      rects[at + 2] = inverseSpan[0];
      rects[at + 3] = inverseSpan[1];
      this.rectVectors[count]!.set(rectX, rectY, inverseSpan[0], inverseSpan[1]);
      const depths = uniforms.smokeShadowDepths.value;
      const depthStart = this.sun.dot(source) + minimum[2];
      const depthWeight = volume.opacity ** 2 * (weights?.get(id) ?? 1);
      depths[at] = depthStart;
      depths[at + 1] = inverseSpan[2];
      depths[at + 2] = depthWeight;
      depths[at + 3] = layer;
      this.depthVectors[count]!.set(depthStart, inverseSpan[2], depthWeight, layer);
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

    const projection = projectVoxels(field, volume, this.cornerGrid, this.expandedCornerGrid,
      this.blendedCore, this.blendedExpanded, this.basis, pixels, layer);
    if (volume.shadowChannel === null) return projection;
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
    const dataTexture = new DataArrayTexture(new Uint8Array(TILE_BYTES * MAX_CASTERS),
      TILE_EDGE, TILE_EDGE, MAX_CASTERS);
    dataTexture.format = RGFormat;
    dataTexture.minFilter = dataTexture.magFilter = LinearFilter;
    this.uniforms.tslAtlas.value = dataTexture;
    return dataTexture;
  }

  dispose(): void {
    this.uniforms.smokeShadowAtlas.value?.dispose();
    this.uniforms.smokeShadowAtlas.value = null;
    this.uniforms.tslAtlas.value = this.fallbackAtlas;
    this.fallbackAtlas.dispose();
    this.setSun(null);
  }
}

export interface SmokeSunShadowUniforms {
  readonly smokeShadowAtlas: { value: DataArrayTexture | null };
  readonly smokeShadowCount: UniformNode<'int', number>;
  readonly smokeShadowU: UniformNode<'vec3', Vector3>;
  readonly smokeShadowV: UniformNode<'vec3', Vector3>;
  readonly smokeShadowSun: UniformNode<'vec3', Vector3>;
  readonly smokeShadowRects: { value: Float32Array };
  readonly smokeShadowDepths: { value: Float32Array };
  readonly tslAtlas: TextureNode;
  readonly tslRects: UniformArrayNode<'vec4'>;
  readonly tslDepths: UniformArrayNode<'vec4'>;
}

/**
 * Evaluates sun visibility through active volumetric smoke clouds at a Three.js
 * world-space receiver position, returning `[1 - SHADOW_COVERAGE_LIMIT, 1]`.
 */
export function tslSmokeSunShadowVisibility(
  worldPosNode: Node<'vec3'>,
  smokeShadowUniforms: SmokeSunShadowUniforms,
): Node<'float'> {
  return Fn(() => {
    const { discardThreshold, blockedSlope, blockedOffset, aheadSoftness, coverageLimit } = SMOKE_SUN_SHADOW_CONFIG.shader;
    const source = vec3(worldPosNode.x, worldPosNode.z.negate(), worldPosNode.y);
    const projected = vec2(dot(source, smokeShadowUniforms.smokeShadowU), dot(source, smokeShadowUniforms.smokeShadowV));
    const depth = dot(source, smokeShadowUniforms.smokeShadowSun);
    const coverage = float(0.0).toVar();
    Loop({ start: int(0), end: int(MAX_CASTERS), type: 'int', condition: '<' }, ({ i }) => {
      If(i.greaterThanEqual(smokeShadowUniforms.smokeShadowCount), () => {
        Break();
      });
      const rect = smokeShadowUniforms.tslRects.element(i);
      const uv = projected.sub(rect.xy).mul(rect.zw);
      If(
        uv.x.lessThanEqual(0.0)
          .or(uv.y.lessThanEqual(0.0))
          .or(uv.x.greaterThanEqual(1.0))
          .or(uv.y.greaterThanEqual(1.0)),
        () => {
          Continue();
        },
      );
      const interval = smokeShadowUniforms.tslDepths.element(i);
      const receiver = depth.sub(interval.x).mul(interval.y);
      If(receiver.greaterThanEqual(1.0), () => {
        Continue();
      });
      const column = smokeShadowUniforms.tslAtlas.sample(uv).depth(interval.w.toInt()).level(float(0)).rg;
      // Expected coverage of the depth pass's uniform stochastic discard at full fade weight.
      If(column.x.lessThanEqual(discardThreshold), () => {
        Continue();
      });
      const blocked = min(float(1.0), column.x.mul(blockedSlope).sub(blockedOffset));
      const ahead = clamp(
        column.y.sub(receiver.mul(column.x)).div(interval.y.mul(aheadSoftness).mul(column.x)),
        0.0,
        1.0,
      );
      coverage.addAssign(blocked.mul(interval.z).mul(ahead));
    });
    // Calibrate the maximum blocked share to the archived ground receiver.
    return float(1.0).sub(min(float(coverageLimit), coverage));
  })();
}
