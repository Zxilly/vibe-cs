import { useQueries, type UseQueryResult } from '@tanstack/react-query';
import { useCallback, useMemo } from 'react';

import { useDesktopClient } from './desktopClient';
import { qk } from './keys';
import { readPlayerKit, readSkinnedModel, type NativePlayerKit, type PlayerModelRole, type SkinnedModel } from './playerAssetBinary';

/** A weapon skin as the replay carries it. */
export interface WeaponPaint {
  readonly kit: number;
  readonly seed: number;
  /** 0 to 1. */
  readonly wear: number;
}

export interface AgentNeed {
  readonly character: number;
  readonly meshGroupMask: string | null;
  readonly glove: WeaponNeed | null;
  readonly role?: PlayerModelRole;
}

export type AgentAssetKey = number | string;

export function agentAssetKey({ character, meshGroupMask, glove, role = 'thirdperson' }: AgentNeed): AgentAssetKey {
  if (role === 'thirdperson' && meshGroupMask === null && glove === null) return character;
  const model = role === 'firstperson' ? `${role}/${character}` : character;
  return `${model}/${role === 'firstperson' ? '' : meshGroupMask ?? ''}/${glove === null ? '' : weaponAssetKey(glove.item, glove.paint)}`;
}

export interface WeaponDecorations {
  readonly stickers: readonly (readonly [number, number, number, number, number, number, number] | null)[];
  readonly charm: readonly [number, number, number, number] | null;
  readonly stattrak: boolean;
  readonly name_tag: boolean;
}

export interface WeaponNeed {
  readonly item: number;
  readonly paint: WeaponPaint | null;
  readonly decorations?: WeaponDecorations;
  readonly role?: PlayerModelRole;
}

/** Every agent and weapon a replay mentions; repeats are fine. */
export interface PlayerAssetNeeds {
  readonly characters: Iterable<number>;
  readonly appearances?: Iterable<AgentNeed>;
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
  readonly kit: NativePlayerKit | null;
  /** By `agentAssetKey`, once settled; null where that agent failed. */
  readonly agents: ReadonlyMap<AgentAssetKey, SkinnedModel | null>;
  /** By `weaponAssetKey`, each once it loaded (null where it failed); one still building is absent. */
  readonly weapons: ReadonlyMap<string, SkinnedModel | null>;
  /** First-person build or decode failures. A resolved stock model also retains the original failure. */
  readonly povDiagnostics: ReadonlyMap<AgentAssetKey, PovAssetDiagnostic>;
}

export interface PovAssetDiagnostic {
  readonly error: unknown;
  readonly stock?: { readonly error: unknown };
}

/** The skin the server builds: none for kit 0, wear in hundredths. */
function builtPaint(paint: WeaponPaint | null): WeaponPaint | null {
  if (paint === null || paint.kit === 0) return null;
  return { kit: paint.kit, seed: paint.seed, wear: Math.round(paint.wear * 100) / 100 };
}

/** Which weapon artifact a weapon is drawn with: equal for every paint the server would draw alike. */
export function weaponAssetKey(item: number, paint: WeaponPaint | null, decorations?: WeaponDecorations, role: PlayerModelRole = 'thirdperson'): string {
  return builtWeaponKey(item, builtPaint(paint), decorations === undefined ? undefined : JSON.stringify(decorations), role);
}

function builtWeaponKey(item: number, paint: WeaponPaint | null, decorations: string | undefined, role: PlayerModelRole): string {
  const appearance = paint === null ? `${item}` : `${item}:${paint.kit}:${paint.seed}:${paint.wear}`;
  const key = role === 'firstperson' ? `${role}/${appearance}` : appearance;
  return decorations === undefined ? key : `${key}/${decorations}`;
}

interface Requests {
  readonly agents: readonly (AgentNeed & { readonly key: AgentAssetKey; readonly role: PlayerModelRole })[];
  readonly weapons: readonly {
    readonly key: string;
    readonly item: number;
    readonly paint: WeaponPaint | null;
    readonly role: PlayerModelRole;
    readonly decorations?: string;
  }[];
}

/* Typed-array views over one buffer each, not a JSON tree. Clearing the map cache invalidates the keys explicitly,
   and a refetch would make every live renderer upload the model again. */
const ARTIFACT = { structuralSharing: false, gcTime: 60_000, staleTime: Number.POSITIVE_INFINITY } as const;

type WeaponRequest = Requests['weapons'][number];

function weaponQuery(client: ReturnType<typeof useDesktopClient>, { key, item, paint, decorations, role }: WeaponRequest) {
  return {
    queryKey: qk.maps.weapon(key),
    queryFn: async ({ signal }: { signal: AbortSignal }) => {
      const options = role === 'firstperson' ? { ...(paint ?? { kit: 0, seed: 0, wear: 0 }), role } : paint;
      const bytes = decorations === undefined ? await client.getWeaponModelBinary(item, options, signal)
        : await client.getWeaponModelBinary(item, options, signal, decorations);
      signal.throwIfAborted();
      return readSkinnedModel(bytes, 'weapon', role);
    },
    ...ARTIFACT,
  };
}

function combineStock(results: UseQueryResult<SkinnedModel>[]) {
  return results.map(({ data, error, isPending }) => ({ data, error, isPending }));
}

/**
 * The kit and every asset `needs` names, as one result that is `settled` once the kit and every agent loaded or
 * failed, so the renderer presents its first frame with every player it will draw. A first replay of a demo can name
 * dozens of painted weapons, each built on first use, so weapons join as they arrive instead of holding that frame.
 * Each asset is its own query, shared by every view that asks for it. `needs` null asks for nothing and never settles.
 */
export function usePlayerAssets(needs: PlayerAssetNeeds | null): PlayerAssets {
  const client = useDesktopClient();
  const signature = useMemo(() => needs === null ? null : JSON.stringify(collect(needs)), [needs]);
  // Keep the request list stable across equivalent needs from separate renders.
  const requests = useMemo((): Requests | null => (signature === null ? null : JSON.parse(signature) as Requests), [signature]);
  const enabled = requests !== null;

  const combine = useCallback((results: UseQueryResult<NativePlayerKit | SkinnedModel>[]): PlayerAssets => {
    const [kit, ...models] = results;
    const outcome = (result: UseQueryResult<NativePlayerKit | SkinnedModel> | undefined) => (result?.data ?? null) as SkinnedModel | null;
    const agents = requests?.agents ?? [];
    const weapons = requests?.weapons ?? [];
    const settled = enabled && [kit, ...models.slice(0, agents.length)].every((result) => !result!.isPending);
    const povDiagnostics = new Map<AgentAssetKey, PovAssetDiagnostic>();
    if (settled) {
      [...agents, ...weapons].forEach(({ key, role }, index) => {
        const result = models[index]!;
        if (role === 'firstperson' && result.isError && result.data === undefined) {
          povDiagnostics.set(key, { error: result.error });
        }
      });
    }
    return {
      settled,
      unavailable: settled && kit!.data === undefined,
      kit: (kit?.data ?? null) as NativePlayerKit | null,
      agents: new Map(settled ? agents.map(({ key }, index) => [key, outcome(models[index])]) : []),
      weapons: new Map(settled
        ? weapons.flatMap(({ key }, index) => {
          const result = models[agents.length + index];
          return result === undefined || result.isPending ? [] : [[key, outcome(result)] as const];
        })
        : []),
      povDiagnostics,
    };
  }, [enabled, requests]);

  const primary = useQueries({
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
      ...(requests?.agents ?? []).map(({ key, character, meshGroupMask, glove, role }) => ({
        queryKey: qk.maps.agent(key),
        queryFn: async ({ signal }: { signal: AbortSignal }) => {
          const appearance = {
            ...(role === 'firstperson' ? { role } : {}),
            ...(meshGroupMask === null ? {} : { mesh_group_mask: meshGroupMask }),
            ...(glove === null ? {} : { glove: glove.item, ...glove.paint }),
          };
          const bytes = role === 'thirdperson' && meshGroupMask === null && glove === null
            ? await client.getAgentModelBinary(character, signal)
            : await client.getAgentModelBinary(character, signal, appearance);
          signal.throwIfAborted();
          return readSkinnedModel(bytes, 'agent', role);
        },
        ...ARTIFACT,
      })),
      ...(requests?.weapons ?? []).map((request) => weaponQuery(client, request)),
    ],
    combine,
  });

  const fallback = useMemo(() => {
    const aliases = new Map<string, string>();
    const stock = new Map<string, WeaponRequest>();
    const weapons = requests?.weapons ?? [];
    const requested = new Set(weapons.map(({ key }) => key));
    for (const { key, item, paint, decorations, role } of weapons) {
      if (role !== 'firstperson' || (paint === null && decorations === undefined) || !primary.povDiagnostics.has(key)) continue;
      const stockKey = weaponAssetKey(item, null, undefined, role);
      aliases.set(key, stockKey);
      if (!requested.has(stockKey)) stock.set(stockKey, { key: stockKey, item, paint: null, role });
    }
    return { aliases, stock: [...stock.values()] };
  }, [requests, primary.povDiagnostics]);

  const stock = useQueries({
    queries: fallback.stock.map((request) => weaponQuery(client, request)),
    combine: combineStock,
  });
  return useMemo(() => {
    if (fallback.aliases.size === 0) return primary;
    const stockByKey = new Map(fallback.stock.map(({ key }, index) => [key, stock[index]!]));
    const weapons = new Map(primary.weapons);
    const povDiagnostics = new Map(primary.povDiagnostics);
    for (const [key, stockKey] of fallback.aliases) {
      const result = stockByKey.get(stockKey);
      // An explicitly requested stock weapon already has a primary query.
      const model = result === undefined ? primary.weapons.get(stockKey) : result.isPending ? undefined : result.data ?? null;
      if (model === undefined) weapons.delete(key);
      else weapons.set(key, model);
      if (model === null) {
        const stockError = result?.error ?? primary.povDiagnostics.get(stockKey)?.error;
        povDiagnostics.set(key, { ...povDiagnostics.get(key)!, stock: { error: stockError } });
      }
    }
    return { ...primary, weapons, povDiagnostics };
  }, [primary, fallback, stock]);
}

/** Each asset once, in a stable order. */
function collect(needs: PlayerAssetNeeds): Requests {
  const agents = new Map<AgentAssetKey, Requests['agents'][number]>();
  for (const character of needs.characters) {
    agents.set(character, { key: character, character, meshGroupMask: null, glove: null, role: 'thirdperson' });
  }
  for (const need of needs.appearances ?? []) {
    const key = agentAssetKey(need);
    const glove = need.glove === null ? null : { item: need.glove.item, paint: builtPaint(need.glove.paint) };
    const role = need.role ?? 'thirdperson';
    agents.set(key, { ...need, key, glove, role, meshGroupMask: role === 'firstperson' ? null : need.meshGroupMask });
  }
  const weapons = new Map<string, Requests['weapons'][number]>();
  for (const need of needs.weapons) {
    const paint = builtPaint(need.paint);
    const decorations = need.decorations === undefined ? undefined : JSON.stringify(need.decorations);
    const role = need.role ?? 'thirdperson';
    const key = builtWeaponKey(need.item, paint, decorations, role);
    if (!weapons.has(key)) weapons.set(key, { key, item: need.item, paint, role, ...(decorations === undefined ? {} : { decorations }) });
  }
  return {
    agents: [...agents.values()].toSorted((a, b) => a.character - b.character || String(a.key).localeCompare(String(b.key))),
    weapons: [...weapons.values()].toSorted((a, b) => a.key < b.key ? -1 : a.key > b.key ? 1 : 0),
  };
}
