import { Data3DTexture, HalfFloatType, LinearFilter, MathUtils, Object3D, RGBAFormat,
  UnsignedByteType, Vector3, Vector4, type Box3, type IUniform } from 'three';

import type { ReplayBulletTrace } from '../../shared/desktop/dto';

import type { MapLightProbe } from '../../data/mapSceneBinary';
import { smokeLightField } from './smokeLightProbe';
import { SmokeBulletChannels, SMOKE_BULLET_LIMIT } from './smokeBulletChannels';
import { SMOKE_BRICK_MASK_WORDS, SMOKE_CELL as CELL, SMOKE_EDGE as EDGE, writeSmokeBrickMask } from './smokeGrid';
import type { SmokeFieldFrame, SmokeFieldSample } from './smokeField';
import type { Point3 } from './sceneMath';
import type { SmokeBlastLight } from './smokeBlast';

const HALF = EDGE * CELL / 2;
const SMOKE_DYE_MIX = 0.4;

const DEFAULT_VOLUME_TINT: Point3 = [0.79, 0.75, 0.68];
const NO_TINT: Point3 = [1, 1, 1];

const LUMA: Point3 = [0.2125, 0.7154, 0.0721];
const luminance = ([red, green, blue]: Point3) => red * LUMA[0] + green * LUMA[1] + blue * LUMA[2];
const VOLUME_BRIGHTNESS = luminance(DEFAULT_VOLUME_TINT);

/**
 * The installed smoke shader blends luminance-matched tint into the scattered
 * light at a base weight of one half. The demo carries the RGB, and the preview
 * uses a slightly weaker tint to fit the reconstructed light.
 */
export function smokeTint(color: Point3 | undefined): Point3 {
  if (color === undefined) return NO_TINT;
  const light = luminance(color);
  if (light === 0) return NO_TINT;
  return [
    1 - SMOKE_DYE_MIX + SMOKE_DYE_MIX * color[0] / light,
    1 - SMOKE_DYE_MIX + SMOKE_DYE_MIX * color[1] / light,
    1 - SMOKE_DYE_MIX + SMOKE_DYE_MIX * color[2] / light,
  ];
}

export type SmokeSceneLight = Record<'mapOutputLinear' | 'toneCurve' | 'toneRange' | 'sunDirection' | 'sunColor', IUniform>;

/** Replayed smoke density in the Source voxel grid. */
export class SmokeVolume {
  private lightGrid: Data3DTexture | null = null;
  private lightProbes: readonly MapLightProbe[] | null = null;
  private readonly lightCenter = new Vector3(NaN, NaN, NaN);
  private readonly bullets = new SmokeBulletChannels();
  private readonly history = new Uint8Array(4 * EDGE ** 3);
  private readonly texture = new Data3DTexture(this.history, EDGE, EDGE, EDGE);
  private readonly uniform = {
    hasSmokeLightGrid: { value: false },
    fieldMix: { value: 0 },
    occupiedBricks: { value: new Uint32Array(SMOKE_BRICK_MASK_WORDS) },
    opacity: { value: 1 },
    smokeAge: { value: 0 },
    smokeClock: { value: 0 },
    smokeTint: { value: new Vector3(...DEFAULT_VOLUME_TINT) },
    blastLight: { value: new Vector4(0, 0, 0, -1) },
    blastOptics: { value: new Vector4() },
    smokeDye: { value: new Vector3(...DEFAULT_VOLUME_TINT) },
    occupiedMin: { value: new Vector3() },
    occupiedMax: { value: new Vector3() },
  };
  readonly object = new Object3D();
  private sample: SmokeFieldSample | null = null;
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
  get shadowField(): SmokeFieldFrame | undefined {
    // The shadow atlas uses a journal endpoint. The visible field can still
    // interpolate on the GPU without a new shadow projection every frame.
    return this.fieldMix < 0.5 ? this.sample?.previous : this.sample?.current;
  }

  setBlastLight(blast: SmokeBlastLight | null): void {
    const light = this.uniform.blastLight.value;
    light.w = -1;
    if (blast !== null && this.uniform.hasSmokeLightGrid.value) {
      const centre = this.object.position;
      const x = blast.position[0] - centre.x;
      const y = blast.position[2] - centre.y;
      const z = -blast.position[1] - centre.z;
      const low = this.uniform.occupiedMin.value;
      const high = this.uniform.occupiedMax.value;
      const dx = Math.max(low.x - x, x - high.x, 0);
      const dz = Math.max(low.z - z, z - high.z, 0);
      const ceiling = 104 - 4 * blast.cover + 45 * blast.upperBand;
      if (dx * dx + dz * dz < 260 ** 2 && low.y < y + ceiling) {
        const tint = blast.ambient * MathUtils.smoothstep(1 - blast.cover, 0.73, 1);
        // A negative value marks an inactive blast, and zero keeps neutral attenuation.
        light.set(x, y, z, tint);
        this.uniform.blastOptics.value.set(blast.direct, blast.ambient, 66 - 11 * blast.cover + 30 * blast.upperBand, ceiling);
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
      this.uniform.smokeTint.value.fromArray(color === undefined ? DEFAULT_VOLUME_TINT : smokeTint(color));
      if (color !== undefined) this.uniform.smokeTint.value.multiplyScalar(VOLUME_BRIGHTNESS);
      const dye = this.uniform.smokeDye.value;
      if (color === undefined) dye.fromArray(DEFAULT_VOLUME_TINT);
      else if (luminance(color) === 0) dye.fromArray(NO_TINT);
      else dye.fromArray(color).multiplyScalar(1 / 255);
    }
    this.uniform.fieldMix.value = sample.blend;
    const previous = sample.previous, current = sample.current;
    this.object.visible = opacity > 0 && ((sample.blend < 1 && previous.expanded.length > 0) || current.expanded.length > 0);
    if (this.sample?.previous.core === previous.core && this.sample.previous.expanded === previous.expanded
      && this.sample.current.core === current.core && this.sample.current.expanded === current.expanded) return;
    this.sample = sample;
    this.history.fill(0);
    const channels = [previous.expanded, current.expanded, previous.core, current.core];
    for (const [channel, spans] of channels.entries()) {
      for (const [start, length, value] of spans) {
        for (let i = start; i < start + length; i++) this.history[4 * i + channel] = value;
      }
    }
    this.texture.needsUpdate = true;
    const runs = [...previous.expanded, ...current.expanded];
    if (!runs.length) return;
    writeSmokeBrickMask(this.uniform.occupiedBricks.value, runs);
    let minX = EDGE, minY = EDGE, minZ = EDGE;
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
    return target.expandByScalar(0.01 + Math.max(target.min.length(), target.max.length()) * 1e-6);
  }

  get lightTexture(): Data3DTexture | null {
    return this.uniform.hasSmokeLightGrid.value ? this.lightGrid : null;
  }

  writeRecord(data: Float32Array, offset: number, slot: Vector3): void {
    const u = this.uniform, bullets = this.bullets.uniforms;
    const position = this.object.position;
    data.set([position.x, position.y, position.z, slot.x], offset);
    data.set([u.occupiedMin.value.x, u.occupiedMin.value.y, u.occupiedMin.value.z, slot.y], offset + 4);
    data.set([u.occupiedMax.value.x, u.occupiedMax.value.y, u.occupiedMax.value.z, slot.z], offset + 8);
    data.set([u.fieldMix.value, u.smokeAge.value, u.opacity.value, u.smokeClock.value], offset + 12);
    data.set([u.smokeTint.value.x, u.smokeTint.value.y, u.smokeTint.value.z, Number(u.hasSmokeLightGrid.value)], offset + 16);
    data.set([u.smokeDye.value.x, u.smokeDye.value.y, u.smokeDye.value.z, bullets.smokeBulletCount.value], offset + 20);
    u.blastLight.value.toArray(data, offset + 24);
    // A float texel preserves all 16 bits in each half of an occupancy word.
    for (const [index, word] of u.occupiedBricks.value.entries()) {
      data[offset + 28 + 2 * index] = word & 0xffff;
      data[offset + 29 + 2 * index] = word >>> 16;
    }
    u.blastOptics.value.toArray(data, offset + 60);
    for (let i = 0; i < bullets.smokeBulletCount.value; ++i) {
      bullets.smokeBulletStarts.value[i]!.toArray(data, offset + 64 + 4 * i);
      bullets.smokeBulletDeltas.value[i]!.toArray(data, offset + 64 + 4 * (SMOKE_BULLET_LIMIT + i));
    }
  }
  dispose(): void {
    this.object.removeFromParent();
    this.texture.dispose();
    this.lightGrid?.dispose();
  }
}
