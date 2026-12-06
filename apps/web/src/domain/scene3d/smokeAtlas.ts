import {
  Data3DTexture, LinearFilter, UnsignedByteType, HalfFloatType, Vector3,
} from 'three';
import type { WebGPURenderer } from 'three/webgpu';

import { SMOKE_EDGE } from './smokeGrid';
import { SMOKE_SLOT_EDGE } from './smokeRayShader';
import type { SmokeVolume } from './smokeVolume';

const SMOKE_ATLAS_CONFIG = {
  channels: 4,
  fallbackMax3DTextureSize: 2048,
  uninitializedVersion: -1,
} as const;

type Grid = Uint8Array | Uint16Array;
interface AtlasSlot {
  volume: SmokeVolume | undefined;
  historyVersion: number;
  lightVersion: number;
}

interface SmokeAtlasBackend {
  readonly device?: { readonly limits?: { readonly maxTextureDimension3D?: number } };
  readonly parameters?: { readonly max3DTextureSize?: number };
}

function readMax3DTextureDimension(renderer: WebGPURenderer): number {
  const backend = (renderer as WebGPURenderer & { readonly backend?: SmokeAtlasBackend }).backend;
  return backend?.device?.limits?.maxTextureDimension3D
    ?? backend?.parameters?.max3DTextureSize
    ?? SMOKE_ATLAS_CONFIG.fallbackMax3DTextureSize;
}

function atlasTexture(width: number, height: number, depth: number, type: typeof UnsignedByteType | typeof HalfFloatType) {
  const texture = new Data3DTexture(null, width, height, depth);
  texture.type = type;
  texture.minFilter = texture.magFilter = LinearFilter;
  texture.source.dataReady = false;
  texture.needsUpdate = true;
  return texture;
}

/** Retain each visible cloud's atlas slot across replay updates. The replicated
 * border makes every trilinear query equivalent to clamping a standalone grid. */
export class SmokeAtlas {
  private history: Data3DTexture | null = null;
  private light: Data3DTexture | null = null;
  private readonly slots: AtlasSlot[] = [];
  private side = 0;
  private height = 0;
  private readonly location = new Vector3();
  private readonly historyUpload = new Data3DTexture(
    new Uint8Array(SMOKE_ATLAS_CONFIG.channels * SMOKE_SLOT_EDGE ** 3),
    SMOKE_SLOT_EDGE, SMOKE_SLOT_EDGE, SMOKE_SLOT_EDGE);
  private readonly lightUpload = new Data3DTexture(
    new Uint16Array(SMOKE_ATLAS_CONFIG.channels * SMOKE_SLOT_EDGE ** 3),
    SMOKE_SLOT_EDGE, SMOKE_SLOT_EDGE, SMOKE_SLOT_EDGE);

  constructor(private readonly renderer: WebGPURenderer) {}

  update(volumes: readonly SmokeVolume[], invSize: Vector3) {
    if (volumes.length > this.slots.length) this.grow(volumes.length);
    const active = new Set(volumes);
    const assigned = new Map<SmokeVolume, number>();
    for (const [index, slot] of this.slots.entries()) {
      if (slot.volume && active.has(slot.volume)) assigned.set(slot.volume, index);
      else slot.volume = undefined;
    }
    let next = 0;
    const locations = volumes.map((volume) => {
      let index = assigned.get(volume);
      if (index === undefined) {
        while (this.slots[next]!.volume) ++next;
        index = next;
        this.slots[index] = {
          volume,
          historyVersion: SMOKE_ATLAS_CONFIG.uninitializedVersion,
          lightVersion: SMOKE_ATLAS_CONFIG.uninitializedVersion,
        };
      }
      this.location.set(index % this.side, Math.floor(index / this.side) % this.height,
        Math.floor(index / (this.side * this.height))).multiplyScalar(SMOKE_SLOT_EDGE);
      const slot = this.slots[index]!;
      const grid = volume.densityTexture, light = volume.lightTexture;
      if (slot.historyVersion !== grid.version) {
        this.upload(grid, this.historyUpload, this.history!);
        slot.historyVersion = grid.version;
      }
      if (light && slot.lightVersion !== light.version) {
        this.upload(light, this.lightUpload, this.light!);
        slot.lightVersion = light.version;
      }
      return this.location.clone();
    });
    const { width, height, depth } = this.history!.image;
    invSize.set(1 / width, 1 / height, 1 / depth);
    return { history: this.history, light: this.light, locations };
  }

  private grow(count: number): void {
    const max3D = readMax3DTextureDimension(this.renderer);
    const limit = Math.floor(max3D / SMOKE_SLOT_EDGE);
    if (count > limit ** 3) throw new Error('Smoke atlas exceeds max 3D texture dimension');
    const side = Math.ceil(Math.cbrt(count));
    const height = Math.min(side, Math.ceil(count / side));
    const depth = Math.ceil(count / (side * height));
    this.history?.dispose();
    this.light?.dispose();
    this.history = atlasTexture(side * SMOKE_SLOT_EDGE, height * SMOKE_SLOT_EDGE, depth * SMOKE_SLOT_EDGE, UnsignedByteType);
    this.light = atlasTexture(side * SMOKE_SLOT_EDGE, height * SMOKE_SLOT_EDGE, depth * SMOKE_SLOT_EDGE, HalfFloatType);
    this.side = side;
    this.height = height;
    this.slots.length = 0;
    for (let i = 0; i < side * height * depth; ++i) {
      this.slots.push({
        volume: undefined,
        historyVersion: SMOKE_ATLAS_CONFIG.uninitializedVersion,
        lightVersion: SMOKE_ATLAS_CONFIG.uninitializedVersion,
      });
    }
  }

  private upload(source: Data3DTexture, transfer: Data3DTexture, destination: Data3DTexture): void {
    const input = source.image.data as Grid;
    const output = transfer.image.data as Grid;
    const stride = SMOKE_ATLAS_CONFIG.channels;
    for (let z = 0; z < SMOKE_SLOT_EDGE; ++z) {
      for (let y = 0; y < SMOKE_SLOT_EDGE; ++y) {
        const from = stride * SMOKE_EDGE * (border(y) + SMOKE_EDGE * border(z));
        const to = stride * SMOKE_SLOT_EDGE * (y + SMOKE_SLOT_EDGE * z);
        output.set(input.subarray(from, from + stride), to);
        output.set(input.subarray(from, from + stride * SMOKE_EDGE), to + stride);
        output.set(
          input.subarray(from + stride * (SMOKE_EDGE - 1), from + stride * SMOKE_EDGE),
          to + stride * (SMOKE_EDGE + 1),
        );
      }
    }
    // The transfer texture remains CPU-backed, so WebGPURenderer writes the 3D subregion directly.
    this.renderer.copyTextureToTexture(transfer, destination, null, this.location);
  }

  releaseClouds(): void {
    for (const slot of this.slots) slot.volume = undefined;
  }

  dispose(): void {
    this.history?.dispose();
    this.light?.dispose();
    this.historyUpload.dispose();
    this.lightUpload.dispose();
  }
}

function border(coordinate: number): number {
  return Math.max(0, Math.min(SMOKE_EDGE - 1, coordinate - 1));
}
