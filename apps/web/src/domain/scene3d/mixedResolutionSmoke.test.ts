import { describe, expect, it, vi } from 'vitest';
import { FloatType, HalfFloatType, RedFormat, RGFormat, RGBAFormat, UnsignedByteType, Vector3, type WebGLRenderer } from 'three';

import { SmokeAtlas } from './smokeAtlas';
import { SmokeTargets, supportsSmokeMoments } from './mixedResolutionSmoke';
import { SmokeVolume } from './smokeVolume';

describe('mixed-resolution smoke targets', () => {
  it('requires both float renderability and float blending', () => {
    for (const renderable of [true, false]) {
      for (const blendable of [true, false]) {
        const has = (extension: string) => extension === 'EXT_color_buffer_float' ? renderable : blendable;
        expect(supportsSmokeMoments({ has })).toBe(renderable && blendable);
      }
    }
  });

  it('retains signed FP32 moments, rounds up each level, and releases each target on resize and dispose', () => {
    const targets = new SmokeTargets();
    const buffers = [targets.halfDepth, targets.quarterDepth, targets.packet, targets.moments, targets.quarterColour, targets.half, targets.fine];
    const released = buffers.map(buffer => {
      const listener = vi.fn();
      buffer.addEventListener('dispose', listener);
      return listener;
    });
    expect(targets.moments.textures.map(texture => [texture.format, texture.type])).toEqual([
      [RedFormat, FloatType], [RGFormat, FloatType], [RGBAFormat, FloatType],
    ]);
    expect([targets.quarterColour.texture.format, targets.quarterColour.texture.type]).toEqual([RGBAFormat, HalfFloatType]);
    expect(targets.packet.textures.map(texture => [texture.format, texture.type])).toEqual([
      [RGBAFormat, HalfFloatType], [RGFormat, HalfFloatType], [RedFormat, UnsignedByteType],
    ]);
    targets.resize(1729, 973);
    expect(buffers.map(({ width, height }) => [width, height])).toEqual([
      [865, 487], [433, 244], [433, 244], [433, 244], [433, 244], [865, 487], [1729, 973],
    ]);
    targets.resize(1729, 973);
    expect(released.map(listener => listener.mock.calls.length)).toEqual([1, 1, 1, 1, 1, 1, 1]);
    targets.resize(1, 1);
    expect(buffers.every(({ width, height }) => width === 1 && height === 1)).toBe(true);
    targets.dispose();
    expect(released.map(listener => listener.mock.calls.length)).toEqual([3, 3, 3, 3, 3, 3, 3]);
  });

  it('replicates two texture gutters, uploads only changed slots, and keeps a surviving grid at its slot', () => {
    const updates: { position: number[]; first: number; border: number; interior: number }[] = [];
    const renderer = {
      getContext: () => ({ MAX_3D_TEXTURE_SIZE: 0, getParameter: () => 256 }),
      copyTextureToTexture: (source: { image: { data: Uint8Array } }, _destination: unknown, _region: null, position: Vector3) => {
        const bytes = source.image.data;
        updates.push({ position: position.toArray(), first: bytes[0]!, border: bytes[4]!, interior: bytes[8]! });
      },
    } as unknown as WebGLRenderer;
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
});
