/**
 * `interaction` project — the player assets of the 3D preview settle together, so the renderer can present its
 * first frame with every player it will draw. No real IPC: the stubs answer with the golden Rust artifacts.
 */

import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

import { waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import { DesktopError } from '../shared/desktop/client';
import { qk } from './keys';
import { agentAssetKey, usePlayerAssets, weaponAssetKey, type PlayerAssetNeeds } from './playerAssets';
import { renderDataHook } from './test/renderDataHook';

/* jsdom's `import.meta.url` is no file URL: the fixtures are found from the web app, where vitest runs. */
const fixture = (name: string) =>
  Uint8Array.from(readFileSync(resolve(process.cwd(), '../../crates/source-assets/src/player_assets/fixtures', name))).buffer;

const NEEDS: PlayerAssetNeeds = {
  characters: [5037, 5036, 5037],
  weapons: [
    { item: 7, paint: null },
    { item: 7, paint: { kit: 0, seed: 9, wear: 0.3 } },
    { item: 7, paint: { kit: 44, seed: 661, wear: 0.1549 } },
    { item: 7, paint: { kit: 44, seed: 661, wear: 0.1511 } },
  ],
};

function client() {
  return {
    getPlayerKitBinary: vi.fn(async () => fixture('player_kit.vpkt')),
    getAgentModelBinary: vi.fn(async (character: number) => {
      if (character === 5036) throw new DesktopError('agent', 503, 'dependency_unavailable');
      return fixture('player_agent.vskm');
    }),
    getWeaponModelBinary: vi.fn(async (_item: number, _paint: unknown) => fixture('player_weapon.vskm')),
  };
}

describe('usePlayerAssets', () => {
  it('asks for each asset once and settles when all of them loaded or failed', async () => {
    const stubs = client();
    const { result } = renderDataHook(() => usePlayerAssets(NEEDS), { client: stubs });
    expect(result.current.settled).toBe(false);
    await waitFor(() => expect(result.current.settled).toBe(true));

    expect(result.current.unavailable).toBe(false);
    expect(result.current.kit!.weapons.get(7)!.delta).toBe('ak');
    expect(stubs.getAgentModelBinary.mock.calls.map(([character]) => character)).toEqual([5036, 5037]);
    expect(result.current.agents.get(5037)!.attach).toBeNull();
    expect(result.current.agents.get(5036)).toBeNull();
    // Kit 0 is unskinned, and the wear counts in hundredths.
    expect(stubs.getWeaponModelBinary.mock.calls.map(([item, paint]) => [item, paint])).toEqual([
      [7, null], [7, { kit: 44, seed: 661, wear: 0.15 }],
    ]);
    expect(weaponAssetKey(7, { kit: 0, seed: 1, wear: 1 })).toBe(weaponAssetKey(7, null));
    expect(result.current.weapons.get(weaponAssetKey(7, { kit: 44, seed: 661, wear: 0.15 }))!.attach).toHaveLength(16);
    expect(result.current.weapons.size).toBe(2);
  });

  it('keeps its result while nothing changes, even for needs built anew', async () => {
    const stubs = client();
    const { result, rerender } = renderDataHook(() => usePlayerAssets({ characters: [5037], weapons: [{ item: 7, paint: null }] }),
      { client: stubs });
    await waitFor(() => expect(result.current.settled).toBe(true));
    const settled = result.current;
    rerender();
    expect(result.current).toBe(settled);
  });

  it('uses the same appearance and decoration keys for lookup and IPC', async () => {
    const stubs = client();
    const paint = { kit: 44, seed: 661, wear: 0.1549 };
    const appearance = { character: 5037, meshGroupMask: '9', glove: { item: 5030, paint } };
    const decorations = { stickers: [null, null, null, null, null], charm: null, stattrak: true, name_tag: false };
    const weapon = { item: 7, paint, decorations };
    const key = weaponAssetKey(weapon.item, paint, decorations);
    const needs = { characters: [], appearances: [appearance, appearance], weapons: [weapon, weapon] };
    const { result } = renderDataHook(() => usePlayerAssets(needs), { client: stubs });

    await waitFor(() => expect(result.current.weapons.get(key)).toBeTruthy());
    expect(result.current.agents.get(agentAssetKey(appearance))).toBeTruthy();
    expect(stubs.getAgentModelBinary).toHaveBeenCalledExactlyOnceWith(5037, expect.any(AbortSignal), {
      mesh_group_mask: '9', glove: 5030, kit: 44, seed: 661, wear: 0.15,
    });
    expect(stubs.getWeaponModelBinary).toHaveBeenCalledExactlyOnceWith(
      7, { kit: 44, seed: 661, wear: 0.15 }, expect.any(AbortSignal), JSON.stringify(decorations),
    );
  });

  it('requests POV assets under distinct keys and checks the returned role', async () => {
    const stubs = client();
    const appearance = { character: 5037, meshGroupMask: '9', glove: null, role: 'firstperson' } as const;
    const key = weaponAssetKey(7, null, undefined, 'firstperson');
    const { result } = renderDataHook(() => usePlayerAssets({
      characters: [5037], appearances: [appearance], weapons: [
        { item: 7, paint: null }, { item: 7, paint: null, role: 'firstperson' },
      ],
    }), { client: stubs });

    await waitFor(() => expect(result.current.weapons.get(key)).toBeNull());
    expect(result.current.agents.get(5037)).toBeTruthy();
    expect(result.current.agents.get(agentAssetKey(appearance))).toBeNull();
    expect(result.current.weapons.get(weaponAssetKey(7, null))).toBeTruthy();
    expect(stubs.getAgentModelBinary).toHaveBeenCalledWith(5037, expect.any(AbortSignal), { role: 'firstperson' });
    expect(stubs.getWeaponModelBinary).toHaveBeenCalledWith(7, { kit: 0, seed: 0, wear: 0, role: 'firstperson' }, expect.any(AbortSignal));
  });

  it('is unavailable without a kit, and asks for nothing without needs', async () => {
    const stubs = { ...client(), getPlayerKitBinary: vi.fn(async (): Promise<ArrayBuffer> => {
      throw new DesktopError('local player assets', 503, 'dependency_unavailable');
    }) };
    const { result } = renderDataHook(() => usePlayerAssets({ characters: [5037], weapons: [] }), { client: stubs });
    await waitFor(() => expect(result.current.settled).toBe(true));
    expect(result.current).toMatchObject({ unavailable: true, kit: null });

    const idle = client();
    const { result: none } = renderDataHook(() => usePlayerAssets(null), { client: idle });
    expect(none.current.settled).toBe(false);
    expect(idle.getPlayerKitBinary).not.toHaveBeenCalled();
  });

  it('keeps every asset under the prefix the map cache cleanup invalidates', async () => {
    const stubs = client();
    const { result, queryClient } = renderDataHook(() => usePlayerAssets(NEEDS), { client: stubs });
    await waitFor(() => expect(result.current.settled).toBe(true));
    const keys = queryClient.getQueryCache().findAll({ queryKey: qk.maps.playerAssets() });
    expect(keys).toHaveLength(1 + 2 + 2);
  });
});
