import { describe, expect, it, vi } from 'vitest';
import {
  BufferGeometry,
  DepthTexture,
  Float32BufferAttribute,
  FloatType,
  HalfFloatType,
  Mesh,
  OneMinusSrcAlphaFactor,
  PerspectiveCamera,
  RedFormat,
  RGFormat,
  RGBAFormat,
  UnsignedByteType,
  Vector3,
} from 'three';
import { WGSLNodeBuilder, WebGPURenderer } from 'three/webgpu';

import type { MapActorProbeUniforms } from './mapActorProbes';
import { MixedResolutionSmoke, SmokeTargets, supportsSmokeMoments } from './mixedResolutionSmoke';
import { SmokeAtlas } from './smokeAtlas';
import type { SmokeNoiseTextures } from './smokeNoiseTexture';
import { SMOKE_TILE } from './smokeRayShader';
import { SmokeVolume, type SmokeSceneLight } from './smokeVolume';

function createHeadlessWebGpuRenderer(): WebGPURenderer {
  const canvas = { width: 1, height: 1, style: {} } as unknown as HTMLCanvasElement;
  const renderer = new WebGPURenderer({ canvas });
  const internal = renderer as unknown as {
    backend: { renderer: WebGPURenderer; device: { features: { has(name: string): boolean }; limits: { maxTextureDimension3D: number } } };
    hasFeature(name: string): boolean;
  };
  internal.backend.renderer = renderer;
  internal.backend.device = {
    features: { has: (name: string) => name === 'float32-blendable' },
    limits: { maxTextureDimension3D: 256 },
  };
  internal.hasFeature = (name: string) => name === 'float32-blendable';
  return renderer;
}

describe('mixed-resolution smoke targets', () => {
  it('requires float32-blendable for mixed-resolution smoke moments', () => {
    expect(supportsSmokeMoments({ hasFeature: (name) => name === 'float32-blendable' })).toBe(true);
    expect(supportsSmokeMoments({ hasFeature: () => false })).toBe(false);
    expect(supportsSmokeMoments({ backend: { device: { features: { has: (name) => name === 'float32-blendable' } } } })).toBe(true);
    expect(supportsSmokeMoments({ backend: { device: { features: { has: () => false } } } })).toBe(false);
  });

  it('retains signed FP32 moments, rounds up each level, and releases each target on resize and dispose', () => {
    const targets = new SmokeTargets();
    const buffers = [targets.halfDepth, targets.quarterDepth, targets.packet, targets.moments, targets.quarterColour, targets.half, targets.fine];
    const released = buffers.map((buffer) => {
      const listener = vi.fn();
      buffer.addEventListener('dispose', listener);
      return listener;
    });
    expect(targets.moments.textures.map((texture) => [texture.format, texture.type])).toEqual([
      [RedFormat, FloatType], [RGFormat, FloatType], [RGBAFormat, FloatType],
    ]);
    expect([targets.quarterColour.texture.format, targets.quarterColour.texture.type]).toEqual([RGBAFormat, HalfFloatType]);
    expect(targets.packet.textures.map((texture) => [texture.format, texture.type])).toEqual([
      [RGBAFormat, HalfFloatType], [RGFormat, HalfFloatType], [RedFormat, UnsignedByteType],
    ]);
    targets.resize(1729, 973);
    expect(buffers.map(({ width, height }) => [width, height])).toEqual([
      [865, 487], [433, 244], [433, 244], [433, 244], [433, 244], [865, 487], [1729, 973],
    ]);
    targets.resize(1729, 973);
    expect(released.map((listener) => listener.mock.calls.length)).toEqual([1, 1, 1, 1, 1, 1, 1]);
    targets.resize(1, 1);
    expect(buffers.every(({ width, height }) => width === 1 && height === 1)).toBe(true);
    targets.dispose();
    expect(released.map((listener) => listener.mock.calls.length)).toEqual([3, 3, 3, 3, 3, 3, 3]);
  });

  it('replicates two texture gutters, uploads only changed slots, and keeps a surviving grid at its slot', () => {
    const updates: { position: number[]; first: number; border: number; interior: number }[] = [];
    const renderer = {
      backend: { device: { limits: { maxTextureDimension3D: 256 } } },
      copyTextureToTexture: (source: { image: { data: Uint8Array } }, _destination: unknown, _region: null, position: Vector3) => {
        const bytes = source.image.data;
        updates.push({ position: position.toArray(), first: bytes[0]!, border: bytes[4]!, interior: bytes[8]! });
      },
    } as unknown as WebGPURenderer;
    const atlas = new SmokeAtlas(renderer);
    const a = new SmokeVolume(), b = new SmokeVolume();
    (a.densityTexture.image.data as Uint8Array).set([7, 0, 0, 0, 31]);
    const invSize = new Vector3();
    const initial = atlas.update([a, b], invSize);
    expect(updates).toEqual([
      { position: [0, 0, 0], first: 7, border: 7, interior: 31 },
      { position: [34, 0, 0], first: 0, border: 0, interior: 0 },
    ]);
    expect(invSize.toArray()).toEqual([1 / 68, 1 / 34, 1 / 34]);
    expect(atlas.update([b], invSize).locations[0]).toEqual(initial.locations[1]);
    expect(updates).toHaveLength(2);
    b.densityTexture.needsUpdate = true;
    atlas.update([b], invSize);
    expect(updates.at(-1)?.position).toEqual([34, 0, 0]);
    expect(updates).toHaveLength(3);
    atlas.dispose();
    a.dispose();
    b.dispose();
  });

  it('packs overlapping tile inputs back to front with a stable depth tie and finite near-plane bounds', () => {
    const renderer = {
      hasFeature: () => false,
      backend: { device: { features: { has: () => false }, limits: { maxTextureDimension3D: 256 } } },
      copyTextureToTexture: vi.fn(),
    } as unknown as WebGPURenderer;
    const smoke = new MixedResolutionSmoke(renderer, {} as SmokeSceneLight, {} as MapActorProbeUniforms);
    const camera = new PerspectiveCamera(65, 1, 1, 1000);
    camera.updateMatrixWorld();
    const width = 65, height = 63;
    const depth = new DepthTexture(width, height);
    // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- CPU packing test only needs a present noise handle; its textures are copied into uniforms and never sampled
    const noise = {} as SmokeNoiseTextures;
    const cloud = (id: string, x: number, z: number) => {
      const volume = new SmokeVolume();
      const core = [[16 * (1 + 32 + 32 ** 2), 1, 128]] as const;
      const field = { core, expanded: core };
      volume.replayId = id;
      volume.object.position.set(x, 0, z);
      volume.object.updateMatrixWorld();
      volume.set({ previous: field, current: field, blend: 1, serverSeconds: 0 }, 0.7, 4, undefined);
      return volume;
    };
    const clouds = [cloud('near', 0, -15), cloud('middle-b', 1, -60), cloud('far', 0, -85), cloud('middle-a', 0, -60)];
    const packed = (order: SmokeVolume[]) => {
      smoke.prepare(camera, { clouds: order, noise }, depth, width, height);
      const { material } = smoke.composite;
      expect(smoke.composite.visible).toBe(true);
      expect(material.depthTest).toBe(false);
      expect(material.depthWrite).toBe(false);
      expect(material.blendDst).toBe(OneMinusSrcAlphaFactor);
      expect(smoke.compositeClipRect.value.toArray()).toEqual([-1, -1, 1, 1]);
      const records = smoke.cloudRecordsTexture!.image;
      const data = smoke.cloudTilesTexture!.image.data as Int32Array;
      const centreTile = 2 * (Math.floor(width / 2 / SMOKE_TILE)
        + Math.ceil(width / SMOKE_TILE) * Math.floor(height / 2 / SMOKE_TILE));
      const indices = data.slice(data[centreTile], data[centreTile + 1]);
      return [...indices].map((index) => {
        const offset = index * 4 * records.width;
        const record = records.data!.slice(offset, offset + 64) as Float32Array;
        expect(record.every(Number.isFinite)).toBe(true);
        return [record[0], record[2]];
      });
    };
    const expected = [[0, -85], [0, -60], [1, -60], [0, -15]];
    expect(packed(clouds)).toEqual(expected);
    expect(packed(clouds.toReversed())).toEqual(expected);
    for (const volume of clouds) volume.dispose();
    smoke.dispose();
    depth.dispose();
  });

  it('compiles all mixed-resolution and direct smoke TSL materials via WGSLNodeBuilder', () => {
    const renderer = createHeadlessWebGpuRenderer();
    const smoke = new MixedResolutionSmoke(renderer, {} as SmokeSceneLight, {} as MapActorProbeUniforms);
    const quad = new BufferGeometry().setAttribute(
      'position',
      new Float32BufferAttribute([0, 0, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0], 3),
    ).setIndex([0, 1, 2, 0, 2, 3]);
    const camera = new PerspectiveCamera();

    for (const mat of smoke.passMaterials) {
      const mesh = new Mesh(quad, mat);
      const builder = new WGSLNodeBuilder(mesh, renderer) as unknown as {
        camera: PerspectiveCamera;
        build(): void;
        vertexShader: string;
        fragmentShader: string;
      };
      builder.camera = camera;
      builder.build();
      expect(builder.vertexShader).toContain('@vertex');
      expect(builder.fragmentShader).toContain('@fragment');
    }

    quad.dispose();
    smoke.dispose();
  });
});
