// @vitest-environment jsdom

import { waitFor } from '@testing-library/react';
import { expect, it, vi } from 'vitest';

import { mockPlayerKit, mockWeaponModel } from '../dev/mockPlayerAssets';
import { usePlayerAssets, weaponAssetKey, type WeaponNeed, type WeaponPaint } from './playerAssets';
import { renderDataHook } from './test/renderDataHook';

const role = 'firstperson';
const paint = { kit: 44, seed: 21, wear: 0.17 };
const decorated: WeaponNeed = { item: 7, role, paint, decorations: {
  stickers: [], charm: null, stattrak: true, name_tag: false,
} };

function pendingAsset() {
  let resolve!: (bytes: ArrayBuffer) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<ArrayBuffer>((accept, fail) => { resolve = accept; reject = fail; });
  return { promise, resolve, reject };
}

it('waits for stock after a POV economy model fails and shares the stock query across finishes', async () => {
  const stock = pendingAsset();
  const economy = pendingAsset();
  const failure = new Error('paint model unavailable');
  const getWeaponModelBinary = vi.fn((_item: number, options: WeaponPaint | null) =>
    options?.kit === 0 ? stock.promise : economy.promise);
  const second = { ...decorated, paint: { ...paint, seed: 22 } };
  const key = weaponAssetKey(7, paint, decorated.decorations, role);
  const secondKey = weaponAssetKey(7, second.paint, second.decorations, role);
  const { result } = renderDataHook(() => usePlayerAssets({ characters: [], weapons: [decorated, second] }), {
    client: { getPlayerKitBinary: vi.fn(async () => mockPlayerKit()), getWeaponModelBinary },
  });

  await waitFor(() => expect(getWeaponModelBinary).toHaveBeenCalledTimes(2));
  expect(result.current.weapons.has(key)).toBe(false);
  expect(getWeaponModelBinary.mock.calls.every(([item, options]) => item === 7 && options?.kit === paint.kit)).toBe(true);
  economy.reject(failure);
  await waitFor(() => expect(getWeaponModelBinary).toHaveBeenCalledTimes(3));
  expect(getWeaponModelBinary).toHaveBeenLastCalledWith(7, { kit: 0, seed: 0, wear: 0, role }, expect.any(AbortSignal));
  expect(result.current.weapons.has(key)).toBe(false);
  expect(result.current.weapons.has(secondKey)).toBe(false);

  stock.resolve(mockWeaponModel(7, role));
  await waitFor(() => expect(result.current.weapons.get(key)?.role).toBe(role));
  expect(result.current.weapons.get(secondKey)).toBe(result.current.weapons.get(key));
  expect(result.current.povDiagnostics.get(key)).toEqual({ error: failure });
});

it('settles with both diagnostics if the economy artifact and the shared stock model fail', async () => {
  const failure = new Error('stock model unavailable');
  const getWeaponModelBinary = vi.fn(async (_item: number, options: WeaponPaint | null) => {
    if (options?.kit === 0) throw failure;
    return mockWeaponModel(7, 'thirdperson'); // Invalid for the requested role.
  });
  const key = weaponAssetKey(7, paint, decorated.decorations, role);
  const stockKey = weaponAssetKey(7, null, undefined, role);
  const { result } = renderDataHook(() => usePlayerAssets({
    characters: [], weapons: [decorated, { item: 7, paint: null, role }],
  }), { client: { getPlayerKitBinary: vi.fn(async () => mockPlayerKit()), getWeaponModelBinary } });

  await waitFor(() => expect(result.current.weapons.get(key)).toBeNull());
  expect(result.current.weapons.get(stockKey)).toBeNull();
  expect(result.current.povDiagnostics.get(key)).toEqual({ error: expect.any(Error), stock: { error: failure } });
  expect(getWeaponModelBinary).toHaveBeenCalledTimes(2);
});
