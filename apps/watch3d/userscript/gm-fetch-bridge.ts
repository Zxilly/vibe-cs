import { GM_xmlhttpRequest } from '$';
import { BILIBILI_ROOM_API } from '../src/player/online';
import type { BridgeStreamCallbacks, BridgeStreamHandle } from '../src/types/bridge';

export const referer = 'https://www.douyu.com/';
type Headers = Record<string, string>;
const allowed = new Set(['https://cstv.fragnet.net', referer.slice(0, -1), 'https://m.douyu.com']);

export function allowOrigin(input?: string) {
  if (!input) return;
  try {
    allowed.add(new URL(input).origin);
  } catch { /* ignore malformed URLs */ }
}

// Unrelated localhost pages can also see the bridge. Limit requests under @connect *.
function requestOptions(input: string, supplied?: Headers) {
  const url = new URL(input);
  if (!['http:', 'https:'].includes(url.protocol) || url.username || url.password) {
    throw new Error('Expected an HTTP(S) URL without credentials');
  }
  const cdn = /(^|\.)(douyu(cdn2?|tv)?\.(cn|com)|akamaized\.net|fragnet\.net|alicdn\.com|myqcloud\.com|qcloudcdn\.com|volcvideo\.com|bytefcdn\.com|byteoversea\.com|wswebcdn\.com|cdn20\.com)$/.test(url.hostname);
  const roomLookup = input.startsWith(BILIBILI_ROOM_API) && /^[1-9]\d{0,2}$/.test(input.slice(BILIBILI_ROOM_API.length));
  if (!cdn && !roomLookup && !allowed.has(url.origin)) {
    if (!confirm(`Allow Watch3D to read ${url.origin} anonymously for this page?`)) {
      throw new Error('Stream origin not approved');
    }
    allowed.add(url.origin);
  }
  const headers: Headers = {};
  for (const [key, value] of Object.entries(supplied ?? {})) {
    if (key.toLowerCase() === 'referer' && value === referer) headers.Referer = referer;
    if (key.toLowerCase() === 'range' && typeof value === 'string' && /^bytes=\d+-\d*$/.test(value)) {
      headers.Range = value;
    }
  }
  // Allow HTTPS CDN 302 redirects (Douyu FLV edge nodes always 302 redirect to regional PoPs).
  return { url: url.href, anonymous: true, redirect: 'follow' as const, headers };
}

function httpError(status: number, detail?: string) {
  const msg = status ? `HTTP ${status}${detail ? ` (${detail})` : ''}` : (detail || 'Network error');
  return Object.assign(new Error(msg), { status });
}

function request<T extends 'arraybuffer' | 'text'>(responseType: T, url: string,
  headers?: Headers, signal?: AbortSignal, data?: string) {
  return new Promise<{ arraybuffer: ArrayBuffer; text: string }[T]>((resolve, reject) => {
    signal?.throwIfAborted();
    const options = requestOptions(url, headers);
    if (data) options.headers['Content-Type'] = 'application/x-www-form-urlencoded';
    const cleanup = () => signal?.removeEventListener('abort', abort);
    const fail = (error: Error) => { cleanup(); reject(error); };
    function abort() {
      fail(new DOMException('Cancelled', 'AbortError'));
      handle.abort();
    }
    const handle = GM_xmlhttpRequest<T>({
      ...options, method: data ? 'POST' : 'GET', data, responseType, timeout: 20000,
      onload(event) {
        cleanup();
        if (event.status >= 200 && event.status < 300) resolve(event.response);
        else reject(httpError(event.status));
      },
      onerror: e => fail(httpError(e.status)),
      ontimeout: () => fail(new Error('Request timed out')),
      onabort: () => fail(new DOMException('Cancelled', 'AbortError')),
    });
    signal?.addEventListener('abort', abort, { once: true });
  });
}

export function douyuText(path: string, signal?: AbortSignal, body?: URLSearchParams) {
  return request('text', referer + path, { Referer: referer }, signal, body?.toString());
}
export function fetchText(url: string, headers?: Headers) {
  return request('text', url, headers);
}
export function fetchBinary(url: string, headers?: Headers) {
  return request('arraybuffer', url, headers);
}

export function openStream(url: string, headers: Headers | undefined,
  callbacks: BridgeStreamCallbacks): BridgeStreamHandle {
  const options = requestOptions(url, headers);
  let handle: BridgeStreamHandle | undefined;
  let reader: ReadableStreamDefaultReader<Uint8Array> | undefined;
  let timer: number;
  let closed = false;
  let progressive = false;
  let sentHeaders = false;

  function finish(error?: Error, silent = false) {
    if (closed) return;
    closed = true;
    clearTimeout(timer);
    handle?.abort();
    void reader?.cancel().catch(() => {});
    if (silent) return;
    if (error) callbacks.onError?.(error);
    else callbacks.onDone?.();
  }
  function accept(event: { status: number; responseHeaders: string }) {
    if (closed || sentHeaders || !event.status) return;
    if (event.status < 200 || event.status >= 300) return finish(httpError(event.status));
    sentHeaders = true;
    const response: Headers = {};
    for (const line of (event.responseHeaders || '').split(/\r?\n/)) {
      const i = line.indexOf(':');
      const name = line.slice(0, i).toLowerCase();
      if (i > 0 && !name.startsWith('set-cookie')) response[name] = line.slice(i + 1).trim();
    }
    callbacks.onHeaders?.(event.status, response);
  }
  const stalled = () => finish(new Error('Stream stalled'));
  function chunk(bytes: Uint8Array) {
    if (closed || !bytes.length) return;
    clearTimeout(timer);
    timer = window.setTimeout(stalled, 20000);
    callbacks.onChunk(bytes);
  }
  function fallback() {
    if (closed || progressive || reader) return;
    progressive = true;
    clearTimeout(timer);
    handle?.abort();
    sentHeaders = false;
    let received = 0;
    function progress(event: { status: number; responseHeaders: string; response: ArrayBuffer }) {
      accept(event);
      const data = event.response;
      if (data?.byteLength > received) {
        const start = received;
        received = data.byteLength;
        chunk(new Uint8Array(data.slice(start)));
      }
    }
    timer = window.setTimeout(stalled, 20000);
    try {
      handle = GM_xmlhttpRequest({
        ...options, method: 'GET', responseType: 'arraybuffer',
        onreadystatechange: accept, onprogress: progress,
        onload: e => { progress(e); finish(); },
        onerror: e => finish(httpError(e.status)), ontimeout: stalled,
        onabort: () => finish(new Error('Stream aborted')),
      });
    } catch (error) { finish(error as Error); }
  }
  async function consume(event: { status: number; responseHeaders: string; response: ReadableStream<Uint8Array> }) {
    if (progressive || closed || reader) return;
    accept(event);
    if (closed || !event.response?.getReader) return;
    clearTimeout(timer);
    timer = window.setTimeout(stalled, 20000);
    try {
      reader = event.response.getReader();
      while (!closed) {
        const { value, done } = await reader.read();
        if (done) return finish();
        chunk(value);
      }
    } catch (error) { finish(error as Error); }
  }
  timer = window.setTimeout(fallback, 8000);
  try {
    handle = GM_xmlhttpRequest({
      ...options, method: 'GET', responseType: 'stream', fetch: true,
      onloadstart: consume,
      onreadystatechange: e => { if (!progressive) accept(e); },
      onload: e => { void consume(e); if (!reader) queueMicrotask(fallback); },
      onerror: e => {
        if (progressive) return;
        if (reader || e.status) finish(httpError(e.status));
        else queueMicrotask(fallback);
      },
      onabort: () => { if (!progressive) finish(new Error('Stream aborted')); },
      ontimeout: stalled,
    });
  } catch { fallback(); }
  return { abort: () => finish(undefined, true) };
}
