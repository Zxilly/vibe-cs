/** The checks every VMSC section decodes its JSON members with. */

export type Pair = readonly [number, number];
export type Triple = readonly [number, number, number];
/** `[a, b, tx, c, d, ty]`: `u' = a*u + b*v + tx`, `v' = c*u + d*v + ty`. */
export type MapAffine = readonly [number, number, number, number, number, number];
export const IDENTITY_AFFINE: MapAffine = [1, 0, 0, 0, 1, 0];
/** Twelve numbers, three rows of four: `out.r = m0*r + m1*g + m2*b + m3`, and so on. */
export type MapColorMatrix = readonly number[];

/** The JSON as received: every member still has to be checked. */
export type Raw = Record<string, unknown>;

/** Views onto the binary section at a manifest's offset, checked to lie inside it. */
export interface BufferViews {
  bytes(offset: unknown, length: number): Uint8Array;
  shorts(offset: unknown, length: number): Uint16Array;
}

export function check(condition: boolean): asserts condition {
  if (!condition) throw new Error('Invalid VMSC');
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

export function member<T extends string>(values: readonly T[], value: unknown): T {
  check(values.includes(value as T));
  return value as T;
}

export function list(value: unknown): readonly unknown[] {
  check(Array.isArray(value));
  return value;
}

export function numbers(value: unknown, length: number): readonly number[] {
  const items = list(value);
  check(items.length === length);
  return items.map(finite);
}

export const pair = (value: unknown) => numbers(value, 2) as Pair;
export const triple = (value: unknown) => numbers(value, 3) as Triple;
export const affine = (value: unknown) => numbers(value, 6) as MapAffine;
export const colorMatrix = (value: unknown): MapColorMatrix => numbers(value, 12);

export function grid(value: unknown): { readonly origin: Triple; readonly step: Triple } {
  const source = object(value);
  const step = triple(source['step']);
  check(step.every((size) => size > 0));
  return { origin: triple(source['origin']), step };
}
