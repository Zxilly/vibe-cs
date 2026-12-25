const MAP_CACHE_NAME = 'watch3d-maps-v1';

let mapCachePromise: Promise<Cache | undefined> | undefined;
function openMapCache(): Promise<Cache | undefined> {
  if (!mapCachePromise) {
    mapCachePromise = typeof caches !== 'undefined'
      ? caches.open(MAP_CACHE_NAME).catch(() => undefined)
      : Promise.resolve(undefined);
  }
  return mapCachePromise;
}

export class EmptyMapResponse extends Error {
  readonly host: string;
  constructor(url: string, status: number) {
    super(`Empty HTTP ${status} response for ${url}`);
    this.host = new URL(url).hostname;
  }
}

interface Span { start: number; end: number } // end is exclusive
interface BufferOptions {
  revision?: string;
  byteLength?: number;
  range?: Span;
  contentType?: string;
  onDelta?: (delta: number) => void;
}

async function readBuffer(response: Response, onDelta?: (delta: number) => void) {
  if (!onDelta || !response.body) return response.arrayBuffer();
  const reader = response.body.getReader();
  const chunks: Uint8Array[] = [];
  let received = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    chunks.push(value);
    received += value.byteLength;
    onDelta(value.byteLength);
  }
  const merged = new Uint8Array(received);
  let offset = 0;
  for (const chunk of chunks) {
    merged.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return merged.buffer;
}

export async function evictCachedPack(url: string) {
  const cache = await openMapCache();
  await cache?.delete(url, { ignoreSearch: true }).catch(() => {});
}

async function cachedBytes(cache: Cache | undefined, key: URL, signal: AbortSignal, expected?: number) {
  const hit = await cache?.match(key).catch(() => undefined);
  const bytes = hit?.ok ? await hit.arrayBuffer().catch(() => undefined) : undefined;
  signal.throwIfAborted();
  if (bytes?.byteLength && (expected === undefined || bytes.byteLength === expected)) return bytes;
}

// Camera movement changes which adjacent images share a request. Reuse
// overlapping spans even when the new selection splits or joins old ones.
async function readPack(cache: Cache | undefined, key: URL, signal: AbortSignal, range: Span,
  total: number, download: (gap?: Span) => Promise<ArrayBuffer>) {
  const parts: (Span & { key: URL })[] = [];
  if (cache) {
    const keys = await cache.keys(key, { ignoreSearch: true }).catch(() => []);
    signal.throwIfAborted();
    for (const request of keys) {
      const base = new URL(request.url);
      const spec = base.searchParams.get('bytes');
      base.searchParams.delete('bytes');
      if (base.href !== key.href) continue;
      if (spec === null) parts.push({ key, start: 0, end: total });
      else {
        const match = /^(\d+)-(\d+)$/.exec(spec);
        if (!match) continue;
        const start = Number(match[1]), end = Number(match[2]) + 1;
        if (start < range.end && end > range.start && start < end && end <= total)
          parts.push({ key: new URL(request.url), start, end });
      }
    }
  }
  parts.sort((a, b) => a.start - b.start || b.end - a.end);
  const gaps: Span[] = [];
  let cursor = range.start;
  let result: Uint8Array<ArrayBuffer> | undefined;
  for (const part of parts) {
    if (cursor === range.end) break;
    if (part.end <= cursor) continue;
    const data = await cachedBytes(cache, part.key, signal, part.end - part.start);
    if (!data) continue;
    if (part.start === range.start && part.end === range.end) return data;
    if (part.start <= range.start && part.end >= range.end)
      return data.slice(range.start - part.start, range.end - part.start);
    if (part.start > cursor) gaps.push({ start: cursor, end: part.start });
    const start = Math.max(cursor, part.start);
    cursor = Math.min(part.end, range.end);
    result ??= new Uint8Array(range.end - range.start);
    result.set(new Uint8Array(data, start - part.start, cursor - start), start - range.start);
  }
  if (!result && range.start === 0 && range.end === total) return download();
  if (cursor < range.end) gaps.push({ start: cursor, end: range.end });
  for (const gap of gaps) {
    const data = await download(gap);
    // A server ignoring Range returned everything, including any later gaps.
    if (data.byteLength === total) return data.slice(range.start, range.end);
    if (!result) return data;
    result.set(new Uint8Array(data), gap.start - range.start);
  }
  return result!.buffer;
}

// IDM can take over a query-suffixed scene.glbuf and return 204 to the page.
// Only Cache Storage sees the revision. Revalidate the original URL on a miss.
export async function fetchCachedBuffer(url: string, signal: AbortSignal, options: BufferOptions = {}) {
  const { revision, byteLength, range, contentType = 'application/octet-stream', onDelta } = options;
  const key = new URL(url);
  if (revision) key.searchParams.set('scene', revision);
  const cache = await openMapCache();
  signal.throwIfAborted();
  if (range) {
    if (byteLength === undefined || range.start < 0 || range.start >= range.end || range.end > byteLength)
      throw new RangeError('Invalid texture pack range');
    const data = await readPack(cache, key, signal, range, byteLength, download);
    onDelta?.(data.byteLength);
    return data;
  }
  const hit = await cachedBytes(cache, key, signal, byteLength);
  if (hit) {
    onDelta?.(hit.byteLength);
    return hit;
  }
  return download();

  async function download(gap?: Span) {
    const span = gap && `${gap.start}-${gap.end - 1}`;
    const response = await fetch(url, { signal, cache: revision ? 'no-cache' : 'default',
      headers: span ? { Range: `bytes=${span}` } : undefined });
    if (!response.ok) throw new Error(`HTTP ${response.status} for ${url}`);
    const partial = response.status === 206;
    // Cross-origin CDNs need not expose Content-Range to script.
    const contentRange = response.headers.get('Content-Range');
    if (partial && (!gap || (contentRange && contentRange !== `bytes ${span}/${byteLength}`))) {
      throw new Error(`Unexpected Content-Range ${contentRange} for ${url}`);
    }
    const data = await readBuffer(response, range ? undefined : onDelta);
    signal.throwIfAborted();
    if (!data.byteLength) throw new EmptyMapResponse(url, response.status);
    const expected = partial && gap ? gap.end - gap.start : byteLength;
    if (expected !== undefined && data.byteLength !== expected) {
      throw new Error(`Expected ${expected} bytes from ${url}, received ${data.byteLength}`);
    }
    if (cache) {
      // Cache Storage rejects 206 responses. Finish HD writes before decode
      // so a failed image can invalidate all its cached spans reliably.
      const target = new URL(key);
      if (partial && span) target.searchParams.set('bytes', span);
      const write = cache.put(target, new Response(data, { headers: { 'Content-Type': contentType } })).catch(() => {});
      if (range) {
        await write;
        signal.throwIfAborted();
      }
    }
    return data;
  }
}
