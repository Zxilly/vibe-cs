import { evictCachedPack, fetchCachedBuffer } from './mapBuffers.ts';

type Vec4 = [number, number, number, number];
interface Layer {
  height: Vec4;
  mask: Vec4;
  correct: number[] | null;
  range: Vec4;
  color: Vec4;
  levels: Vec4;
  overlay: Vec4;
}
export interface SurfaceProfile {
  ao: number;
  slope: number;
  tint?: Vec4;
  blend?: {
    threshold: Vec4;
    red: Vec4;
    upper: boolean;
    softness: number;
    border: { tint: number[]; offset: number; softness: number; strength: number } | null;
  };
  signed?: boolean;
  amount?: number;
  layers?: Layer[];
}

function row(value: unknown, size = 4) {
  return Array.isArray(value) && value.length === size && value.every(Number.isFinite);
}

function validate(profile: SurfaceProfile | null) {
  if (!profile || !Number.isFinite(profile.ao) || !Number.isFinite(profile.slope)) return;
  if (profile.tint && !row(profile.tint)) return;
  const blend = profile.blend;
  if (blend && (typeof blend.upper !== 'boolean' || !row(blend.threshold) ||
      !row(blend.red) || !Number.isFinite(blend.softness))) return;
  const edge = blend?.border;
  if (edge && (!row(edge.tint, 3) || ![edge.offset, edge.softness, edge.strength].every(Number.isFinite))) return;
  if (profile.layers && (typeof profile.signed !== 'boolean' || !Array.isArray(profile.layers) ||
      profile.layers.length > 3 || !Number.isFinite(profile.amount) ||
      !profile.layers.every(l => l && row(l.height) && row(l.mask) && row(l.range) && row(l.color) &&
        row(l.levels) && row(l.overlay) && (!l.correct || row(l.correct, 12))))) return;
  return profile;
}

export async function decodeProfiles(buffer: ArrayBuffer, revision: string) {
  const stream = new Blob([buffer]).stream().pipeThrough(new DecompressionStream('gzip'));
  const data = await new Response(stream).json();
  if (data.revision !== revision || !Array.isArray(data.materials)) throw new Error('Invalid map surface profiles');
  return (data.materials as Array<SurfaceProfile | null>).map(validate);
}

// Fetch in parallel with the geometry. The small per-batch response table
// has to match the glTF revision. Never reuse an invalid CDN response.
export async function loadProfiles(gltfUrl: string, revision: string, signal: AbortSignal) {
  const url = new URL(`surfaces-${revision}.glbuf`, gltfUrl).href;
  return await loadMapTable(url, revision, signal, decodeProfiles) ?? [];
}

export async function loadMapTable<T>(url: string, revision: string, signal: AbortSignal,
  decode: (data: ArrayBuffer, revision: string) => Promise<T>): Promise<T | undefined> {
  const request = AbortSignal.any([signal, AbortSignal.timeout(5000)]);
  if (request.aborted) return;
  // CacheStorage operations are not abortable. Bound those as well as
  // the network response so optional detail can never block the map.
  const stop = new Promise<undefined>(resolve => request.addEventListener('abort', () => resolve(undefined), { once: true }));
  return Promise.race([read(), stop]);

  async function read() {
    const data = await fetchCachedBuffer(url, request, { revision }).catch(() => undefined);
    if (!data || request.aborted) return;
    try {
      return await decode(data, revision);
    } catch {
      if (!request.aborted) void evictCachedPack(url);
      return;
    }
  }
}
