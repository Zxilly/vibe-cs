import { readFileSync } from 'node:fs';
import { deflateSync, inflateSync } from 'node:zlib';

import { expect } from 'vitest';

import { crc32 } from '../compressedBinary';

export const fixture = (): ArrayBuffer => Uint8Array.from(readFileSync(new URL('./fixtures/replay-v18.bin', import.meta.url))).buffer;
export const INVALID = '回放数据无效或超出限制，请重新生成。';

export function rewrite(mutate: (payload: Uint8Array) => Uint8Array | void): ArrayBuffer {
  const bytes = new Uint8Array(fixture());
  const original = Uint8Array.from(inflateSync(bytes.subarray(16)));
  const payload = mutate(original) ?? original;
  const compressed = deflateSync(payload);
  const out = new Uint8Array(16 + compressed.length);
  out.set(bytes.subarray(0, 16)); out.set(compressed, 16);
  new DataView(out.buffer).setUint32(8, payload.length, true);
  new DataView(out.buffer).setUint32(12, crc32(payload), true);
  return out.buffer;
}

export function stringTableOffset(payload: Uint8Array): number {
  const view = new DataView(payload.buffer, payload.byteOffset, payload.byteLength);
  const fidelity = 4 + view.getUint32(0, true);
  return fidelity + 4 + view.getUint32(fidelity, true);
}

function u16At(payload: Uint8Array, offset: number): number {
  return new DataView(payload.buffer, payload.byteOffset, payload.byteLength).getUint16(offset, true);
}

/** Offset of the look palette: after the string table and the roster. */
export function lookPaletteOffset(payload: Uint8Array): number {
  let offset = stringTableOffset(payload);
  const strings = u16At(payload, offset); offset += 2;
  for (let index = 0; index < strings; index += 1) offset += 2 + u16At(payload, offset);
  return offset + 2 + u16At(payload, offset) * 5;
}

export function firstPlayerOffset(payload: Uint8Array): number {
  const view = new DataView(payload.buffer, payload.byteOffset, payload.byteLength);
  const palette = lookPaletteOffset(payload);
  const count = view.getUint16(palette, true);
  let offset = palette + 2;
  for (let index = 0; index < count; index += 1) {
    const painted = payload[offset + 5] === 1;
    offset += 6 + (painted ? 12 : 0);
    offset += 4 + view.getUint32(offset, true);
  }
  return offset + 4 + 4 + 1;
}

function afterDelta(payload: Uint8Array, offset: number): number {
  while ((payload[offset++]! & 128) !== 0) { /* skip continuation bytes */ }
  return offset;
}

export function firstMotionOffset(payload: Uint8Array): number {
  let offset = firstPlayerOffset(payload) + 1;
  for (let axis = 0; axis < 3; axis += 1) offset = afterDelta(payload, offset);
  return offset + 14;
}

/** Offset of the first player's pose header, after its 51-byte motion record including inspection. */
export function firstPoseOffset(payload: Uint8Array): number {
  return firstMotionOffset(payload) + 51;
}

/** Index of `text` in the shared string table. */
export function stringIndex(payload: Uint8Array, text: string): number {
  let offset = stringTableOffset(payload);
  const count = u16At(payload, offset); offset += 2;
  const decoder = new TextDecoder();
  for (let index = 0; index < count; index += 1) {
    const length = u16At(payload, offset);
    if (decoder.decode(payload.subarray(offset + 2, offset + 2 + length)) === text) return index;
    offset += 2 + length;
  }
  throw new Error(`missing string ${text}`);
}

/**
 * Replaces the first player's absent pose header with `header`, followed by `samples` ([clip, phase, weight] triples)
 * and `tail` little-endian 16-bit words (velocity, AimCS pitch and shooting sample fields).
 */
export function firstPose(
  payload: Uint8Array, header: number, samples: readonly (readonly [number, number, number])[], tail: readonly (number | { u8: number })[] = [],
): Uint8Array {
  const at = firstPoseOffset(payload);
  expect(payload[at]).toBe(0);
  const fields = [...samples.flat(), ...tail];
  const size = fields.reduce<number>((n, v) => n + (typeof v === 'number' ? 2 : 1), 0);
  const next = new Uint8Array(payload.length + size);
  next.set(payload.subarray(0, at));
  next[at] = header;
  const view = new DataView(next.buffer);
  let cursor = at + 1;
  for (const field of fields) {
    if (typeof field === 'number') {
      view.setUint16(cursor, field, true);
      cursor += 2;
    } else {
      view.setUint8(cursor++, field.u8);
    }
  }
  next.set(payload.subarray(at + 1), cursor);
  return next;
}

/** Appends `text` to the shared string table, returning the payload and the new string's index. */
export function appendString(payload: Uint8Array, text: string): [Uint8Array, number] {
  let offset = stringTableOffset(payload);
  const count = u16At(payload, offset); offset += 2;
  for (let index = 0; index < count; index += 1) offset += 2 + u16At(payload, offset);
  const bytes = new TextEncoder().encode(text);
  const next = new Uint8Array(payload.length + 2 + bytes.length);
  next.set(payload.subarray(0, offset));
  const view = new DataView(next.buffer);
  view.setUint16(stringTableOffset(payload), count + 1, true);
  view.setUint16(offset, bytes.length, true);
  next.set(bytes, offset + 2);
  next.set(payload.subarray(offset), offset + 2 + bytes.length);
  return [next, count];
}

export function firstXDelta(payload: Uint8Array, encoding: readonly number[]): Uint8Array {
  const offset = firstPlayerOffset(payload) + 1;
  const end = afterDelta(payload, offset);
  const next = new Uint8Array(payload.length + encoding.length - (end - offset));
  next.set(payload.subarray(0, offset));
  next.set(encoding, offset);
  next.set(payload.subarray(end), offset + encoding.length);
  return next;
}

export function smokeCellsOffset(payload: Uint8Array): number {
  const offset = Buffer.from(payload).indexOf(Buffer.from([1, 0, 11, 0, 0, 0, 16, 0, 0, 0, 212, 3, 0, 0, 2, 0, 3, 0, 255, 128, 32, 0, 0, 2, 2, 0, 0, 46, 134, 1, 0]));
  expect(offset).toBeGreaterThanOrEqual(0);
  return offset + 18;
}

export function detonationTableOffset(payload: Uint8Array): number {
  return combatTableOffset(payload) - 4 - 3 * 28 - 4 - 2 * 20;
}

export function combatTableOffset(payload: Uint8Array): number {
  const drops = 1 + 3 * 12 + 4 * 28;
  return dynamicPropTableOffset(payload) - 3 * 4 - 11 - (11 + 2 + 6 * 12 + 4 + 3 * 2 + drops) - 7;
}

export function dynamicPropTableOffset(payload: Uint8Array): number {
  return payload.length - 2 - 2 * 35 - 3 * 5 - 3 * 17;
}
