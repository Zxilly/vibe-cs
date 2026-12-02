/*
 * The container every artifact from source-assets is framed in: four magic bytes, u32 version, u32 JSON length,
 * u32 CRC32 (it guards the Rust disk cache only), the JSON manifest padded to four bytes, then the binary
 * section. Manifest offsets count from the start of the binary section and are multiples of four; a member that
 * does not apply is null, never left out. Each kind's reader checks every member of its manifest with these helpers.
 *
 * No Three imports: this module is loaded with the page, the renderer is not.
 */

export type TextureEncoding = 'bc1' | 'bc3' | 'bc7' | 'rgba8' | 'r8' | 'bc4' | 'bc5' | 'bc6h';

export interface AssetTexture<E extends TextureEncoding = TextureEncoding> {
  readonly encoding: E;
  /** Largest first; the chain usually stops at 4x4 and is uploaded exactly as listed. */
  readonly mips: readonly { readonly width: number; readonly height: number; readonly data: Uint8Array }[];
}

/** The JSON as received: every member still has to be checked. */
export type Raw = Record<string, unknown>;

export class InvalidAssetContainer extends Error {}

export function check(condition: boolean): asserts condition {
  if (!condition) throw new InvalidAssetContainer('Invalid asset container');
}

export function object(value: unknown): Raw {
  check(typeof value === 'object' && value !== null && !Array.isArray(value));
  return value as Raw;
}

/** A member that may be null but not left out. */
export function optional<T>(value: unknown, decode: (value: unknown) => T): T | null {
  return value === null ? null : decode(value);
}

export function finite(value: unknown): number {
  check(typeof value === 'number' && Number.isFinite(value));
  return value;
}

export function finites<K extends string>(source: Raw, ...keys: K[]): Record<K, number> {
  return Object.fromEntries(keys.map((key) => [key, finite(source[key])])) as Record<K, number>;
}

export function count(value: unknown): number {
  check(typeof value === 'number' && Number.isSafeInteger(value) && value >= 0);
  return value;
}

export function within(value: unknown, low: number, high: number): number {
  const number = count(value);
  check(number >= low && number <= high);
  return number;
}

export function flag(value: unknown): boolean {
  check(typeof value === 'boolean');
  return value;
}

export function text(value: unknown): string {
  check(typeof value === 'string');
  return value;
}

export function member<T extends string>(values: readonly T[], value: unknown): T {
  check(values.includes(value as T));
  return value as T;
}

export function list(value: unknown): readonly unknown[] {
  check(Array.isArray(value));
  return value;
}

export function numbers(value: unknown, length: number): number[] {
  const items = list(value);
  check(items.length === length);
  return items.map(finite);
}

/** A short or long mip would only surface as a GL error and a black surface. */
export function levelBytes(encoding: TextureEncoding, width: number, height: number): number {
  if (encoding === 'r8') return width * height;
  if (encoding === 'rgba8') return width * height * 4;
  return Math.ceil(width / 4) * Math.ceil(height / 4) * (encoding === 'bc1' || encoding === 'bc4' ? 8 : 16);
}

const HEADER_BYTES = 16;

export interface AssetContainer {
  readonly manifest: Raw;
  /** Where in the buffer a view of `length` bytes at a manifest offset starts, once it is known to fit. */
  at(offset: unknown, length: number): number;
  bytes(offset: unknown, length: number): Uint8Array;
  uint16s(offset: unknown, length: number): Uint16Array;
  uint32s(offset: unknown, length: number): Uint32Array;
  float32s(offset: unknown, length: number): Float32Array;
  /** A texture member whose encoding is one of `encodings` and whose levels lie in the binary section. */
  texture<E extends TextureEncoding>(value: unknown, encodings: readonly E[]): AssetTexture<E>;
}

/** Open a container of the given four-character magic and version; any mismatch throws. */
export function openAssetContainer(buffer: ArrayBuffer, magic: string, version: number): AssetContainer {
  check(magic.length === 4 && buffer.byteLength >= HEADER_BYTES);
  const header = new DataView(buffer);
  for (let index = 0; index < 4; index += 1) check(header.getUint8(index) === magic.charCodeAt(index));
  check(header.getUint32(4, true) === version);
  const jsonLength = header.getUint32(8, true);
  const base = HEADER_BYTES + jsonLength;
  check(jsonLength % 4 === 0 && base <= buffer.byteLength);
  const manifest = object(JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(new Uint8Array(buffer, HEADER_BYTES, jsonLength))));
  const at = (offset: unknown, length: number): number => {
    const relative = count(offset);
    check(relative % 4 === 0 && base + relative + length <= buffer.byteLength);
    return base + relative;
  };
  const bytes = (offset: unknown, length: number) => new Uint8Array(buffer, at(offset, length), length);
  return {
    manifest,
    at,
    bytes,
    uint16s: (offset, length) => new Uint16Array(buffer, at(offset, length * 2), length),
    uint32s: (offset, length) => new Uint32Array(buffer, at(offset, length * 4), length),
    float32s: (offset, length) => new Float32Array(buffer, at(offset, length * 4), length),
    texture: (value, encodings) => {
      const texture = object(value);
      const encoding = member(encodings, texture['encoding']);
      const mips = list(texture['mips']).map((entry) => {
        const mip = object(entry);
        const width = count(mip['width']);
        const height = count(mip['height']);
        const length = count(mip['length']);
        check(width > 0 && height > 0 && length === levelBytes(encoding, width, height));
        return { width, height, data: bytes(mip['offset'], length) };
      });
      check(mips.length > 0);
      return { encoding, mips };
    },
  };
}
