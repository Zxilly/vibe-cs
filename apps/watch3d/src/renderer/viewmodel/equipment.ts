import { evictCachedPack, fetchCachedBuffer } from '../mapBuffers.ts';
import { EXPORTED_WEAPONS } from '../itemKey.ts';

export interface PackedItem { id: string; size: number }
type Kind = 'rigs' | 'looks' | 'sources';
export const base = import.meta.env?.VITE_MAP_ASSET_BASE_URL?.replace(/\/$/, '');
export const hostedEquipment = !!base;
const indices = {
  rigs: import.meta.env?.VITE_RIG_CATALOG,
  looks: import.meta.env?.VITE_LOOK_CATALOG,
  sources: import.meta.env?.VITE_SOURCE_CATALOG,
};
export const hostedSources = !!(base && indices.sources);
export const hostedLooks = !!(base && indices.looks);
const identifier = /^[0-9a-f]{64}$/;

function validKey(kind: Kind, key: string) {
  if (kind === 'rigs') return EXPORTED_WEAPONS.has(key);
  if (kind === 'looks') return identifier.test(key);
  return validSourcePath(key);
}

export function validSourcePath(key: string) {
  return key.length <= 1024 && key.toLowerCase() === key && !/[^ -~]|[:\\]/.test(key)
    && key.split('/').every(part => part && part !== '.' && part !== '..');
}

async function fingerprint(data: ArrayBuffer | Uint8Array<ArrayBuffer>) {
  const hash = await crypto.subtle.digest('SHA-256', data);
  return Array.from(new Uint8Array(hash), b => b.toString(16).padStart(2, '0')).join('');
}

export function parseCatalog(kind: Kind, json: unknown) {
  if (!json || typeof json !== 'object' || Array.isArray(json)) throw Error('Invalid equipment index');
  const entries = new Map<string, PackedItem>();
  for (const [key, value] of Object.entries(json)) {
    if (!validKey(kind, key)
      || typeof value?.id !== 'string' || !identifier.test(value.id) || !Number.isSafeInteger(value.size)
      || value.size < (kind === 'sources' ? 1 : 4)
      || value.size > ({ rigs: 128, looks: 192, sources: 256 }[kind]) * 1024 * 1024) {
      throw Error('Invalid equipment entry');
    }
    entries.set(key, { id: value.id, size: value.size });
  }
  if (!entries.size) throw Error('Empty equipment index');
  if (kind === 'sources' && !entries.has('scripts/items/items_game.txt')) throw Error('Missing item definitions');
  return entries;
}

const pending = new Map<Kind, Promise<Map<string, PackedItem>>>();
export function equipmentCatalog(kind: Kind) {
  let index = pending.get(kind);
  if (!index) {
    index = readCatalog(kind).catch(error => { pending.delete(kind); throw error; });
    pending.set(kind, index);
  }
  return index;
}

async function readCatalog(kind: Kind) {
  const id = indices[kind];
  if (!identifier.test(id)) throw Error('Missing equipment revision');
  const res = await fetch(`${base}/${kind}/${id}.json`, { credentials: 'omit', signal: AbortSignal.timeout(12_000) });
  if (!res.ok) throw Error('Equipment index HTTP ' + res.status);
  const bytes = await res.arrayBuffer();
  if (await fingerprint(bytes) !== id) throw Error('Wrong equipment revision');
  return parseCatalog(kind, JSON.parse(new TextDecoder().decode(bytes)));
}

// Bound the output before expanding the gzip payload. Cache only compressed
// bytes on disk. Uncompressed geometry belongs to the active selection.
export async function unpack(data: ArrayBuffer, entry: PackedItem, signal: AbortSignal) {
  const reader = new Blob([data]).stream().pipeThrough(new DecompressionStream('gzip'), { signal }).getReader();
  const result = new Uint8Array(entry.size);
  let offset = 0;
  for (;;) {
    const { value, done } = await reader.read();
    if (done) break;
    if (offset + value.length > result.length) {
      await reader.cancel();
      throw Error('Oversized equipment buffer');
    }
    result.set(value, offset);
    offset += value.length;
  }
  if (offset !== result.length || await fingerprint(result) !== entry.id) throw Error('Damaged equipment buffer');
  signal.throwIfAborted();
  return result.buffer;
}

type Compressed = 'rigs' | 'looks' | 'compositor';
export async function equipmentBuffer(kind: Compressed, item: PackedItem, signal: AbortSignal): Promise<ArrayBuffer>;
export async function equipmentBuffer(kind: Compressed, item: PackedItem, signal: AbortSignal,
  canDecode: (bytes: number) => boolean): Promise<ArrayBuffer | undefined>;
export async function equipmentBuffer(kind: Compressed, item: PackedItem, signal: AbortSignal,
  canDecode?: (bytes: number) => boolean) {
  signal.throwIfAborted();
  const url = `${base}/${kind}/${item.id}.glbuf`;
  const buffer = await fetchCachedBuffer(url, signal);
  // A large upcoming receiver may only fit in the compressed disk cache.
  // Recheck after the download so a switch in flight still uses this buffer.
  if (canDecode && !canDecode(item.size)) return;
  try {
    return await unpack(buffer, item, signal);
  } catch (error) {
    if (!signal.aborted) await evictCachedPack(url);
    throw error;
  }
}

export async function compositorModule() {
  const id = import.meta.env?.VITE_COMPOSITOR_REVISION;
  const size = Number(import.meta.env?.VITE_COMPOSITOR_SIZE);
  const signal = AbortSignal.timeout(45_000);
  if (import.meta.env?.DEV && !id) {
    const response = await fetch('/__watch3d-rigs/compositor.wasm', { signal });
    if (!response.ok) throw Error('Run pnpm build:appearance to build the compositor');
    return WebAssembly.compileStreaming(response);
  }
  if (!base || !identifier.test(id) || !Number.isSafeInteger(size) || size < 8 || size > 32 * 1024 * 1024) {
    throw Error('Invalid compositor revision');
  }
  return WebAssembly.compile(await equipmentBuffer('compositor', { id, size }, signal));
}

export async function recordedLook(body: string, signal: AbortSignal, canDecode: (bytes: number) => boolean) {
  const index = await equipmentCatalog('looks');
  const item = index.get(await fingerprint(new TextEncoder().encode(body)));
  // Never substitute another player's paint, wear, stickers or gloves.
  if (item) return equipmentBuffer('looks', item, signal, canDecode);
}
