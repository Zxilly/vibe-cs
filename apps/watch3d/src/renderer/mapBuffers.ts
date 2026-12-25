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

interface BufferOptions {
  revision?: string;
  byteLength?: number;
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

// IDM can take over a query-suffixed scene.glbuf and return 204 to the page.
// Only Cache Storage sees the revision. Revalidate the original URL on a miss.
export async function fetchCachedBuffer(url: string, signal: AbortSignal, options: BufferOptions = {}) {
  const { revision, byteLength, contentType = 'application/octet-stream', onDelta } = options;
  const key = new URL(url);
  if (revision) key.searchParams.set('scene', revision);
  const cache = await openMapCache();
  signal.throwIfAborted();
  if (cache) {
    const hit = await cache.match(key).catch(() => undefined);
    const bytes = hit?.ok ? await hit.arrayBuffer().catch(() => undefined) : undefined;
    signal.throwIfAborted();
    if (bytes?.byteLength && (byteLength === undefined || bytes.byteLength === byteLength)) {
      onDelta?.(bytes.byteLength);
      return bytes;
    }
  }

  const response = await fetch(url, { signal, cache: revision ? 'no-cache' : 'default' });
  if (!response.ok) throw new Error(`HTTP ${response.status} for ${url}`);
  const data = await readBuffer(response, onDelta);
  signal.throwIfAborted();
  if (!data.byteLength) throw new EmptyMapResponse(url, response.status);
  if (byteLength !== undefined && data.byteLength !== byteLength) {
    throw new Error(`Expected ${byteLength} bytes from ${url}, received ${data.byteLength}`);
  }
  if (cache) {
    void cache.put(key, new Response(data, { headers: { 'Content-Type': contentType } })).catch(() => {});
  }
  return data;
}
