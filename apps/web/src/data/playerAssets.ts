import { useQueries, type UseQueryResult } from '@tanstack/react-query';
import { useCallback, useMemo } from 'react';

import { useDesktopClient } from './desktopClient';
import { qk } from './keys';
import { readPlayerKit, readSkinnedModel, type PlayerKit, type SkinnedModel } from './playerAssetBinary';

/** A weapon skin as the replay carries it. */
export interface WeaponPaint {
  readonly kit: number;
  readonly seed: number;
  /** 0 to 1. */
  readonly wear: number;
}

export interface WeaponNeed {
  readonly item: number;
  readonly paint: WeaponPaint | null;
}

/** Every agent and weapon a replay mentions; repeats are fine. */
export interface PlayerAssetNeeds {
  readonly characters: Iterable<number>;
  readonly weapons: Iterable<WeaponNeed>;
}

export interface PlayerAssets {
  /**
   * The kit and every agent asked for is loaded or failed: every player can be drawn. Weapons keep arriving after
   * this, each one built from the installation on first use.
   */
  readonly settled: boolean;
  /**
   * Settled without a kit, which no player model can be posed without: no installation, or one the models cannot
   * be read from. Show that player models are unavailable.
   */
  readonly unavailable: boolean;
  readonly kit: PlayerKit | null;
  /** By character, once settled; null where that agent failed. */
  readonly agents: ReadonlyMap<number, SkinnedModel | null>;
  /** By `weaponAssetKey`, each once it loaded (null where it failed); one still building is absent. */
  readonly weapons: ReadonlyMap<string, SkinnedModel | null>;
}

/** The skin the server builds: none for kit 0, wear in hundredths. */
function builtPaint(paint: WeaponPaint | null): WeaponPaint | null {
  if (paint === null || paint.kit === 0) return null;
  return { kit: paint.kit, seed: paint.seed, wear: Math.round(paint.wear * 100) / 100 };
}

/** Which weapon artifact a weapon is drawn with: equal for every paint the server would draw alike. */
export function weaponAssetKey(item: number, paint: WeaponPaint | null): string {
  const built = builtPaint(paint);
  return built === null ? `${item}` : `${item}:${built.kit}:${built.seed}:${built.wear}`;
}

interface Requests {
  readonly characters: readonly number[];
  readonly weapons: readonly { readonly key: string; readonly item: number; readonly paint: WeaponPaint | null }[];
}

/* Typed-array views over one buffer each, not a JSON tree. Clearing the map cache invalidates the keys explicitly,
   and a refetch would make every live renderer upload the model again. */
const ARTIFACT = { structuralSharing: false, gcTime: 60_000, staleTime: Number.POSITIVE_INFINITY } as const;

/**
 * The kit and every asset `needs` names, as one result that is `settled` once the kit and every agent loaded or
 * failed, so the renderer presents its first frame with every player it will draw. A first replay of a demo can name
 * dozens of painted weapons, each built on first use, so weapons join as they arrive instead of holding that frame.
 * Each asset is its own query, shared by every view that asks for it. `needs` null asks for nothing and never settles.
 */
export function usePlayerAssets(needs: PlayerAssetNeeds | null): PlayerAssets {
  const client = useDesktopClient();
  const signature = needs === null ? null : JSON.stringify(collect(needs));
  const requests = useMemo((): Requests | null => (signature === null ? null : JSON.parse(signature) as Requests), [signature]);
  const enabled = requests !== null;

  const combine = useCallback((results: UseQueryResult<PlayerKit | SkinnedModel>[]): PlayerAssets => {
    const [kit, ...models] = results;
    const outcome = (result: UseQueryResult<PlayerKit | SkinnedModel> | undefined) => (result?.data ?? null) as SkinnedModel | null;
    const characters = requests?.characters ?? [];
    const weapons = requests?.weapons ?? [];
    const settled = enabled && [kit, ...models.slice(0, characters.length)].every((result) => !result!.isPending);
    return {
      settled,
      unavailable: settled && kit!.data === undefined,
      kit: (kit?.data ?? null) as PlayerKit | null,
      agents: new Map(settled ? characters.map((character, index) => [character, outcome(models[index])]) : []),
      weapons: new Map(settled
        ? weapons.flatMap(({ key }, index) => {
          const result = models[characters.length + index];
          return result === undefined || result.isPending ? [] : [[key, outcome(result)] as const];
        })
        : []),
    };
  }, [enabled, requests]);

  return useQueries({
    queries: [
      {
        queryKey: qk.maps.playerKit(),
        queryFn: async ({ signal }: { signal: AbortSignal }) => {
          const bytes = await client.getPlayerKitBinary(signal);
          signal.throwIfAborted();
          return readPlayerKit(bytes);
        },
        enabled,
        ...ARTIFACT,
      },
      ...(requests?.characters ?? []).map((character) => ({
        queryKey: qk.maps.agent(character),
        queryFn: async ({ signal }: { signal: AbortSignal }) => {
          const bytes = await client.getAgentModelBinary(character, signal);
          signal.throwIfAborted();
          return readSkinnedModel(bytes, 'agent');
        },
        ...ARTIFACT,
      })),
      ...(requests?.weapons ?? []).map(({ key, item, paint }) => ({
        queryKey: qk.maps.weapon(key),
        queryFn: async ({ signal }: { signal: AbortSignal }) => {
          const bytes = await client.getWeaponModelBinary(item, paint, signal);
          signal.throwIfAborted();
          return readSkinnedModel(bytes, 'weapon');
        },
        ...ARTIFACT,
      })),
    ],
    combine,
  });
}

/** Each asset once, in a stable order. */
function collect(needs: PlayerAssetNeeds): Requests {
  const characters = [...new Set(needs.characters)].sort((a, b) => a - b);
  const weapons = new Map<string, Requests['weapons'][number]>();
  for (const { item, paint } of needs.weapons) {
    const key = weaponAssetKey(item, paint);
    if (!weapons.has(key)) weapons.set(key, { key, item, paint: builtPaint(paint) });
  }
  return { characters, weapons: [...weapons.values()].sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0)) };
}
