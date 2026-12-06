import { Data3DTexture, HalfFloatType, LinearFilter, MathUtils, Object3D, RGBAFormat,
  UnsignedByteType, Vector3, Vector4, type Box3 } from 'three';

import type { ReplayBulletTrace } from '../../shared/desktop/dto';

import type { MapLightProbe } from '../../data/mapSceneBinary';
import { smokeLightField } from './smokeLightProbe';
import { SmokeBulletChannels, SMOKE_BULLET_LIMIT } from './smokeBulletChannels';
import { SMOKE_BRICK_MASK_WORDS, SMOKE_CELL as CELL, SMOKE_EDGE as EDGE, writeSmokeBrickMask, type SmokeVoxelRuns } from './smokeGrid';
import type { SmokeFieldFrame, SmokeFieldSample } from './smokeField';
import type { Point3 } from './sceneMath';
import type { SmokeBlastLight } from './smokeBlast';

const HALF = EDGE * CELL / 2;

const SMOKE_VOLUME_CONFIG = {
  dyeMix: 0.4,
  defaultTint: [0.79, 0.75, 0.68] as Point3,
  neutralTint: [1, 1, 1] as Point3,
  lumaWeights: [0.2125, 0.7154, 0.0721] as Point3,
  rgbByteScale: 255,
  rgbaChannels: 4,
  inactiveBlastTint: -1,
  blast: {
    maxRadiusSq: 260 ** 2,
    ceilingBase: 104,
    ceilingCoverDrop: 4,
    ceilingUpperBandBoost: 45,
    midHeightBase: 66,
    midHeightCoverDrop: 11,
    midHeightUpperBandBoost: 30,
    tintSmoothstepMin: 0.73,
    tintSmoothstepMax: 1,
  },
  depthBoundsSlack: {
    base: 0.01,
    distanceScale: 1e-6,
  },
  /** Float offsets into each packed RGBA32F cloud record row. */
  recordFloatOffset: {
    positionAndSlotX: 0,
    occupiedMinAndSlotY: 4,
    occupiedMaxAndSlotZ: 8,
    state: 12,
    tintAndLightFlag: 16,
    dyeAndBulletCount: 20,
    blastLight: 24,
    occupiedBricks: 28,
    blastOptics: 60,
    bulletStarts: 64,
  },
  brickHalfWordMask: 0xffff,
  brickHighWordShift: 16,
} as const;

const luminance = ([red, green, blue]: Point3) =>
  red * SMOKE_VOLUME_CONFIG.lumaWeights[0]
  + green * SMOKE_VOLUME_CONFIG.lumaWeights[1]
  + blue * SMOKE_VOLUME_CONFIG.lumaWeights[2];
const VOLUME_BRIGHTNESS = luminance(SMOKE_VOLUME_CONFIG.defaultTint);
const coreMass = new WeakMap<SmokeVoxelRuns, number>();

function densityMass(runs: SmokeVoxelRuns): number {
  let mass = coreMass.get(runs);
  if (mass === undefined) {
    mass = runs.reduce((sum, [, count, density]) => sum + count * density, 0);
    coreMass.set(runs, mass);
  }
  return mass;
}

function sameRuns(a: SmokeVoxelRuns, b: SmokeVoxelRuns): boolean {
  return a === b || a.length === b.length && a.every(([start, count, density], i) => {
    const other = b[i]!;
    return start === other[0] && count === other[1] && density === other[2];
  });
}

/** Sweep run boundaries, treating gaps in either journal endpoint as zero density. */
function blendRuns(from: SmokeVoxelRuns, to: SmokeVoxelRuns, blend: number): SmokeVoxelRuns {
  if (from === to) return from;
  const result: [number, number, number][] = [];
  let i = 0, j = 0;
  let at = Math.min(from[0]?.[0] ?? Infinity, to[0]?.[0] ?? Infinity);
  while (at < Infinity) {
    const a = from[i], b = to[j];
    const aStart = a?.[0] ?? Infinity, bStart = b?.[0] ?? Infinity;
    const aEnd = a ? aStart + a[1] : Infinity, bEnd = b ? bStart + b[1] : Infinity;
    const next = Math.min(at < aStart ? aStart : aEnd, at < bStart ? bStart : bEnd);
    const density = MathUtils.lerp(at < aStart ? 0 : a![2], at < bStart ? 0 : b![2], blend);
    if (density > 0) {
      const last = result.at(-1);
      if (last && last[0] + last[1] === at && last[2] === density) last[1] += next - at;
      else result.push([at, next - at, density]);
    }
    at = next;
    if (at === aEnd) i++;
    if (at === bEnd) j++;
  }
  return result;
}

/**
 * The installed smoke shader blends luminance-matched tint into the scattered
 * light at a base weight of one half. The demo carries the RGB, and the preview
 * uses a slightly weaker tint to fit the reconstructed light.
 */
export function smokeTint(color: Point3 | undefined): Point3 {
  if (color === undefined) return SMOKE_VOLUME_CONFIG.neutralTint;
  const light = luminance(color);
  if (light === 0) return SMOKE_VOLUME_CONFIG.neutralTint;
  const mixWeight = SMOKE_VOLUME_CONFIG.dyeMix;
  return [
    1 - mixWeight + mixWeight * color[0] / light,
    1 - mixWeight + mixWeight * color[1] / light,
    1 - mixWeight + mixWeight * color[2] / light,
  ];
}

export interface SmokeSceneLight {
  readonly mapOutputLinear: { value: boolean };
  readonly toneCurve: { value: Vector4 };
  readonly toneRange: { value: Vector4 };
  readonly sunDirection: { value: Vector3 };
  readonly sunColor: { value: Vector3 };
}

/** Replayed smoke density in the Source voxel grid. */
export class SmokeVolume {
  private lightGrid: Data3DTexture | null = null;
  private lightProbes: readonly MapLightProbe[] | null = null;
  private readonly lightCenter = new Vector3(NaN, NaN, NaN);
  private readonly bullets = new SmokeBulletChannels();
  private readonly history = new Uint8Array(SMOKE_VOLUME_CONFIG.rgbaChannels * EDGE ** 3);
  private readonly texture = new Data3DTexture(this.history, EDGE, EDGE, EDGE);
  private readonly uniform = {
    hasSmokeLightGrid: { value: false },
    fieldMix: { value: 0 },
    occupiedBricks: { value: new Uint32Array(SMOKE_BRICK_MASK_WORDS) },
    opacity: { value: 1 },
    smokeAge: { value: 0 },
    smokeClock: { value: 0 },
    smokeTint: { value: new Vector3(...SMOKE_VOLUME_CONFIG.defaultTint) },
    blastLight: { value: new Vector4(0, 0, 0, SMOKE_VOLUME_CONFIG.inactiveBlastTint) },
    blastOptics: { value: new Vector4() },
    smokeDye: { value: new Vector3(...SMOKE_VOLUME_CONFIG.defaultTint) },
    occupiedMin: { value: new Vector3() },
    occupiedMax: { value: new Vector3() },
  };
  readonly object = new Object3D();
  replayId = '';
  private sample: SmokeFieldSample | null = null;
  private sameShadowEndpoints = false;
  private shadowBlend: { phase: number; field: SmokeFieldFrame } | undefined;
  private previousColor: Point3 | undefined;

  constructor() {
    this.texture.format = RGBAFormat;
    this.texture.type = UnsignedByteType;
    this.texture.magFilter = LinearFilter;
    this.texture.minFilter = LinearFilter;
  }

  setLightProbes(probes: readonly MapLightProbe[] | null, center: Point3): void {
    const position = this.lightCenter;
    if (this.lightProbes === probes && position.x === center[0] && position.y === center[1] && position.z === center[2]) return;
    this.lightProbes = probes;
    position.fromArray(center);
    this.uniform.hasSmokeLightGrid.value = Boolean(probes?.length);
    if (!probes?.length) return;
    const data = smokeLightField(probes, center);
    if (this.lightGrid === null) {
      this.lightGrid = new Data3DTexture(data, EDGE, EDGE, EDGE);
      this.lightGrid.type = HalfFloatType;
      this.lightGrid.format = RGBAFormat;
      this.lightGrid.magFilter = this.lightGrid.minFilter = LinearFilter;
    }
    this.lightGrid.image.data = data;
    this.lightGrid.needsUpdate = true;
  }

  get fieldMix(): number { return this.uniform.fieldMix.value; }
  get shadowChannel(): 0 | 1 | null {
    const phase = Math.fround(this.fieldMix);
    if (phase === 1) return 1;
    return phase === 0 || this.sameShadowEndpoints ? 0 : null;
  }

  get hasShadowField(): boolean {
    const sample = this.sample;
    if (!sample) return false;
    const channel = this.shadowChannel;
    return (channel !== 1 && sample.previous.core.length > 0) || (channel !== 0 && sample.current.core.length > 0);
  }

  get shadowDensity(): number {
    const sample = this.sample!;
    const channel = this.shadowChannel;
    if (channel === 0) return densityMass(sample.previous.core);
    if (channel === 1) return densityMass(sample.current.core);
    return MathUtils.lerp(densityMass(sample.previous.core), densityMass(sample.current.core), Math.fround(this.fieldMix));
  }

  get shadowField(): SmokeFieldFrame | undefined {
    const sample = this.sample;
    if (!sample) return undefined;
    const channel = this.shadowChannel;
    if (channel !== null) return channel === 0 ? sample.previous : sample.current;
    // Match the phase stored in the Float32 GPU record without quantizing the
    // interpolated voxels back to bytes before projection.
    const phase = Math.fround(this.fieldMix);
    if (this.shadowBlend?.phase !== phase) {
      const { previous, current } = sample;
      const core = blendRuns(previous.core, current.core, phase);
      const expanded = previous.core === previous.expanded && current.core === current.expanded
        ? core : blendRuns(previous.expanded, current.expanded, phase);
      this.shadowBlend = { phase, field: { core, expanded } };
    }
    return this.shadowBlend.field;
  }

  setBlastLight(blast: SmokeBlastLight | null): void {
    const light = this.uniform.blastLight.value;
    light.w = SMOKE_VOLUME_CONFIG.inactiveBlastTint;
    if (blast !== null && this.uniform.hasSmokeLightGrid.value) {
      const cfg = SMOKE_VOLUME_CONFIG.blast;
      const centre = this.object.position;
      const x = blast.position[0] - centre.x;
      const y = blast.position[2] - centre.y;
      const z = -blast.position[1] - centre.z;
      const low = this.uniform.occupiedMin.value;
      const high = this.uniform.occupiedMax.value;
      const dx = Math.max(low.x - x, x - high.x, 0);
      const dz = Math.max(low.z - z, z - high.z, 0);
      const ceiling = cfg.ceilingBase - cfg.ceilingCoverDrop * blast.cover + cfg.ceilingUpperBandBoost * blast.upperBand;
      if (dx * dx + dz * dz < cfg.maxRadiusSq && low.y < y + ceiling) {
        const tint = blast.ambient * MathUtils.smoothstep(1 - blast.cover, cfg.tintSmoothstepMin, cfg.tintSmoothstepMax);
        // A negative value marks an inactive blast, and zero keeps neutral attenuation.
        light.set(x, y, z, tint);
        this.uniform.blastOptics.value.set(
          blast.direct,
          blast.ambient,
          cfg.midHeightBase - cfg.midHeightCoverDrop * blast.cover + cfg.midHeightUpperBandBoost * blast.upperBand,
          ceiling,
        );
      }
    }
  }
  get densityTexture(): Data3DTexture { return this.texture; }
  setBulletTraces(traces: readonly ReplayBulletTrace[], tick: number, tickRate: number, born: number): void {
    this.bullets.set(traces, tick, tickRate, born, this.object.position, this.uniform.occupiedMin.value, this.uniform.occupiedMax.value);
  }
  get opacity(): number { return this.uniform.opacity.value; }

  set(sample: SmokeFieldSample, opacity: number, age: number, color: Point3 | undefined): void {
    this.uniform.opacity.value = opacity;
    this.uniform.smokeAge.value = age;
    this.uniform.smokeClock.value = sample.serverSeconds;
    if (color !== this.previousColor) {
      this.previousColor = color;
      this.uniform.smokeTint.value.fromArray(color === undefined ? SMOKE_VOLUME_CONFIG.defaultTint : smokeTint(color));
      if (color !== undefined) this.uniform.smokeTint.value.multiplyScalar(VOLUME_BRIGHTNESS);
      const dye = this.uniform.smokeDye.value;
      if (color === undefined) dye.fromArray(SMOKE_VOLUME_CONFIG.defaultTint);
      else if (luminance(color) === 0) dye.fromArray(SMOKE_VOLUME_CONFIG.neutralTint);
      else dye.fromArray(color).multiplyScalar(1 / SMOKE_VOLUME_CONFIG.rgbByteScale);
    }
    this.uniform.fieldMix.value = sample.blend;
    const previous = sample.previous, current = sample.current;
    this.object.visible = opacity > 0 && ((sample.blend < 1 && previous.expanded.length > 0) || current.expanded.length > 0);
    if (this.sample?.previous.core === previous.core && this.sample.previous.expanded === previous.expanded
      && this.sample.current.core === current.core && this.sample.current.expanded === current.expanded) return;
    this.sample = sample;
    this.shadowBlend = undefined;
    this.sameShadowEndpoints = sameRuns(previous.core, current.core)
      && (previous.expanded === previous.core && current.expanded === current.core || sameRuns(previous.expanded, current.expanded));
    this.history.fill(0);
    const channels = [previous.expanded, current.expanded, previous.core, current.core];
    for (const [channel, spans] of channels.entries()) {
      for (const [start, length, value] of spans) {
        for (let i = start; i < start + length; i++) this.history[SMOKE_VOLUME_CONFIG.rgbaChannels * i + channel] = value;
      }
    }
    this.texture.needsUpdate = true;
    const runs = [...previous.expanded, ...current.expanded];
    if (!runs.length) return;
    writeSmokeBrickMask(this.uniform.occupiedBricks.value, runs);
    let minX: number = EDGE, minY: number = EDGE, minZ: number = EDGE;
    let maxX = 0, maxY = 0, maxZ = 0;
    for (const [start, length] of runs) {
      const end = start + length - 1;
      const firstRow = Math.floor(start / EDGE), lastRow = Math.floor(end / EDGE);
      const firstZ = Math.floor(firstRow / EDGE), lastZ = Math.floor(lastRow / EDGE);
      minX = Math.min(minX, firstRow === lastRow ? start % EDGE : 0);
      maxX = Math.max(maxX, firstRow === lastRow ? end % EDGE : EDGE - 1);
      minY = Math.min(minY, firstZ === lastZ ? firstRow % EDGE : 0);
      maxY = Math.max(maxY, firstZ === lastZ ? lastRow % EDGE : EDGE - 1);
      minZ = Math.min(minZ, firstZ);
      maxZ = Math.max(maxZ, lastZ);
    }
    // Linear filtering extends a cell's support half a cell past each face.
    const lower = (cell: number) => Math.max(-HALF, (cell - 0.5) * CELL - HALF);
    const upper = (cell: number) => Math.min(HALF, (cell + 1.5) * CELL - HALF);
    this.uniform.occupiedMin.value.set(lower(minX), lower(minZ), -upper(maxY));
    this.uniform.occupiedMax.value.set(upper(maxX), upper(maxZ), -lower(minY));
  }

  /** Filtered occupied bounds used by depth culling and ray binning. */
  depthBounds(target: Box3): Box3 {
    target.set(this.uniform.occupiedMin.value, this.uniform.occupiedMax.value).applyMatrix4(this.object.matrixWorld);
    // Match the slack used for static map bounds around float32 vertex transforms.
    const { base, distanceScale } = SMOKE_VOLUME_CONFIG.depthBoundsSlack;
    return target.expandByScalar(base + Math.max(target.min.length(), target.max.length()) * distanceScale);
  }

  get lightTexture(): Data3DTexture | null {
    return this.uniform.hasSmokeLightGrid.value ? this.lightGrid : null;
  }

  writeRecord(data: Float32Array, offset: number, slot: Vector3): void {
    const u = this.uniform, bullets = this.bullets.uniforms;
    const position = this.object.position;
    const off = SMOKE_VOLUME_CONFIG.recordFloatOffset;
    const stride = SMOKE_VOLUME_CONFIG.rgbaChannels;
    data.set([position.x, position.y, position.z, slot.x], offset + off.positionAndSlotX);
    data.set([u.occupiedMin.value.x, u.occupiedMin.value.y, u.occupiedMin.value.z, slot.y], offset + off.occupiedMinAndSlotY);
    data.set([u.occupiedMax.value.x, u.occupiedMax.value.y, u.occupiedMax.value.z, slot.z], offset + off.occupiedMaxAndSlotZ);
    data.set([u.fieldMix.value, u.smokeAge.value, u.opacity.value, u.smokeClock.value], offset + off.state);
    data.set([u.smokeTint.value.x, u.smokeTint.value.y, u.smokeTint.value.z, Number(u.hasSmokeLightGrid.value)], offset + off.tintAndLightFlag);
    data.set([u.smokeDye.value.x, u.smokeDye.value.y, u.smokeDye.value.z, bullets.smokeBulletCount.value], offset + off.dyeAndBulletCount);
    u.blastLight.value.toArray(data, offset + off.blastLight);
    // A float texel preserves all 16 bits in each half of an occupancy word.
    for (const [index, word] of u.occupiedBricks.value.entries()) {
      data[offset + off.occupiedBricks + 2 * index] = word & SMOKE_VOLUME_CONFIG.brickHalfWordMask;
      data[offset + off.occupiedBricks + 2 * index + 1] = word >>> SMOKE_VOLUME_CONFIG.brickHighWordShift;
    }
    u.blastOptics.value.toArray(data, offset + off.blastOptics);
    for (let i = 0; i < bullets.smokeBulletCount.value; ++i) {
      bullets.smokeBulletStarts.value[i]!.toArray(data, offset + off.bulletStarts + stride * i);
      bullets.smokeBulletDeltas.value[i]!.toArray(data, offset + off.bulletStarts + stride * (SMOKE_BULLET_LIMIT + i));
    }
  }
  dispose(): void {
    this.object.removeFromParent();
    this.texture.dispose();
    this.lightGrid?.dispose();
  }
}
