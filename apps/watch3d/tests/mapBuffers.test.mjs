import assert from 'node:assert/strict';
import test from 'node:test';
import { EmptyMapResponse, evictCachedPack, fetchCachedBuffer } from '../src/renderer/mapBuffers.ts';

const origin = 'https://example.org/maps/de_nuke/';
const entries = new Map();
const cache = {
  async match(key) { return entries.get(key.href)?.clone(); },
  async put(key, response) { entries.set(key.href, response); },
  async keys(key, { ignoreSearch }) {
    const match = value => {
      const url = new URL(value);
      if (ignoreSearch) url.search = '';
      return url.href;
    };
    return [...entries.keys()].filter(url => match(url) === match(key)).map(url => new Request(url));
  },
  async delete(key, options) {
    for (const request of await this.keys(key, options)) entries.delete(request.url);
  },
};
globalThis.caches = { open: async () => cache };

test('a single HTTP range keeps the wire URL bare and caches only the validated span', async t => {
  const url = origin + 'hd-12345678.glbuf';
  const { signal } = new AbortController();
  const response = t.mock.method(globalThis, 'fetch', async (request, { headers }) => {
    assert.equal(request, url);
    assert.equal(headers.Range, 'bytes=3-5');
    return new Response('def', { status: 206, headers: { 'Content-Range': 'bytes 3-5/9' } });
  });
  const load = () => fetchCachedBuffer(url, signal, { byteLength: 9, range: { start: 3, end: 6 } });
  assert.equal(new TextDecoder().decode(await load()), 'def');
  assert.equal(new TextDecoder().decode(await load()), 'def');
  assert.equal(response.mock.callCount(), 1);
  assert.equal(entries.has(url), false);
  assert.equal(entries.get(url + '?bytes=3-5').status, 200);
});

test('a host ignoring Range feeds other slices from the same cached whole pack', async t => {
  const url = origin + 'hd-12345679.glbuf';
  const { signal } = new AbortController();
  const response = t.mock.method(globalThis, 'fetch', async () => new Response('abcdefghi'));
  const load = start => fetchCachedBuffer(url, signal, { byteLength: 9, range: { start, end: start + 3 } });
  assert.equal(new TextDecoder().decode(await load(3)), 'def');
  assert.equal(new TextDecoder().decode(await load(6)), 'ghi');
  assert.equal(response.mock.callCount(), 1);
  assert.ok(entries.has(url));
});

test('changing the view splits and joins cached spans, downloading only missing bytes in order', async t => {
  const url = origin + 'hd-1234567b.glbuf';
  const { signal } = new AbortController();
  const requests = [];
  const data = 'abcdefghi';
  let active = 0, peak = 0;
  t.mock.method(globalThis, 'fetch', async (request, { headers }) => {
    assert.equal(request, url);
    requests.push(headers.Range);
    peak = Math.max(peak, ++active);
    await Promise.resolve();
    active--;
    const [, start, end] = /^bytes=(\d+)-(\d+)$/.exec(headers.Range);
    return new Response(data.slice(Number(start), Number(end) + 1), { status: 206 });
  });
  const load = async (start, end) => new TextDecoder().decode(await fetchCachedBuffer(url, signal,
    { byteLength: data.length, range: { start, end } }));
  assert.equal(await load(2, 7), 'cdefg');
  assert.equal(await load(3, 5), 'de');
  assert.equal(await load(0, 9), data);
  assert.equal(await load(1, 8), 'bcdefgh');
  assert.deepEqual(requests, ['bytes=2-6', 'bytes=0-1', 'bytes=7-8']);
  assert.equal(peak, 1);
});

test('overlapping old spans are clipped and truncated or unrelated entries cannot fill a gap', async t => {
  const url = origin + 'hd-1234567c.glbuf';
  const { signal } = new AbortController();
  entries.set(url + '?bytes=0-4', new Response('abcde'));
  entries.set(url + '?bytes=3-6', new Response('defg'));
  entries.set(url + '?bytes=7-8', new Response('h'));
  entries.set(url + '?scene=other&bytes=7-8', new Response('xx'));
  const fetch = t.mock.method(globalThis, 'fetch', async (_, { headers }) => {
    assert.equal(headers.Range, 'bytes=7-8');
    return new Response('hi', { status: 206 });
  });
  const bytes = await fetchCachedBuffer(url, signal, { byteLength: 9, range: { start: 1, end: 9 } });
  assert.equal(new TextDecoder().decode(bytes), 'bcdefghi');
  assert.equal(fetch.mock.callCount(), 1);
});

test('a whole response fulfills all gaps and a bad image can evict just that pack before retry', async t => {
  const url = origin + 'hd-1234567d.glbuf';
  const other = origin + 'hd-1234567e.glbuf';
  const { signal } = new AbortController();
  entries.set(url + '?bytes=2-5', new Response('cdef'));
  entries.set(other + '?bytes=2-5', new Response('cdef'));
  const requests = [];
  t.mock.method(globalThis, 'fetch', async (_, { headers }) => {
    requests.push(headers?.Range);
    return new Response('abcdefghi');
  });
  const load = async (start, end) => new TextDecoder().decode(await fetchCachedBuffer(url, signal,
    { byteLength: 9, range: { start, end } }));
  assert.equal(await load(1, 8), 'bcdefgh');
  assert.equal(await load(0, 9), 'abcdefghi');
  assert.ok(entries.has(url));
  await evictCachedPack(url);
  assert.ok(!entries.has(url) && !entries.has(url + '?bytes=2-5'));
  assert.ok(entries.has(other + '?bytes=2-5'));
  assert.equal(await load(0, 9), 'abcdefghi');
  assert.deepEqual(requests, ['bytes=1-1', undefined]);
});

test('aborting the first gap prevents remaining range requests and keeps completed spans', async t => {
  const url = origin + 'hd-1234567f.glbuf';
  entries.set(url + '?bytes=2-5', new Response('cdef'));
  const controller = new AbortController();
  const fetch = t.mock.method(globalThis, 'fetch', async () => {
    controller.abort();
    return new Response('ab', { status: 206 });
  });
  await assert.rejects(fetchCachedBuffer(url, controller.signal,
    { byteLength: 9, range: { start: 0, end: 9 } }), { name: 'AbortError' });
  assert.equal(fetch.mock.callCount(), 1);
  assert.ok(!entries.has(url + '?bytes=0-1'));
  assert.ok(entries.has(url + '?bytes=2-5'));
});

test('wrong or truncated partial responses never poison a retry without an exposed Content-Range', async t => {
  const url = origin + 'hd-1234567a.glbuf';
  const { signal } = new AbortController();
  const responses = [
    new Response('abc', { status: 206, headers: { 'Content-Range': 'bytes 0-2/9' } }),
    new Response('de', { status: 206 }), new Response('def', { status: 206 }),
  ];
  t.mock.method(globalThis, 'fetch', async () => responses.shift());
  const load = () => fetchCachedBuffer(url, signal, { byteLength: 9, range: { start: 3, end: 6 } });
  await assert.rejects(load, /Unexpected Content-Range/);
  await assert.rejects(load, /Expected 3 bytes/);
  assert.equal(new TextDecoder().decode(await load()), 'def');
});

test('scene revisions partition Cache Storage without ever changing the binary request URL', async t => {
  for (const file of ['scene.glbuf', 'scene_3.glbuf', 'detail.glbuf']) {
    const url = origin + file;
    const { signal } = new AbortController();
    let calls = 0, loaded = 0;
    const fetch = t.mock.method(globalThis, 'fetch', async (request, options) => {
      assert.equal(request, url);
      assert.equal(options.cache, 'no-cache');
      return new Response(new Uint8Array([++calls, 0, 0]));
    });
    const load = revision => fetchCachedBuffer(url, signal, {
      revision, byteLength: 3, onDelta: n => { loaded += n; },
    });
    assert.equal(new Uint8Array(await load('aaa'))[0], 1);
    assert.equal(new Uint8Array(await load('aaa'))[0], 1);
    assert.equal(new Uint8Array(await load('bbb'))[0], 2);
    assert.equal(loaded, 9);
    assert.equal(calls, 2);
    assert.ok(entries.has(url + '?scene=aaa'));
    assert.ok(entries.has(url + '?scene=bbb'));
    fetch.mock.restore();
  }
});

test('empty and truncated responses never reach cache or the decoder and a retry can recover', async t => {
  const url = origin + 'hd-11223344.glbuf';
  const { signal } = new AbortController();
  const load = () => fetchCachedBuffer(url, signal, { byteLength: 4 });
  const responses = [new Response(null, { status: 204 }), new Response(''), new Response('12'), new Response('1234')];
  t.mock.method(globalThis, 'fetch', async () => responses.shift());
  await assert.rejects(load, err => err instanceof EmptyMapResponse && err.host === 'example.org');
  await assert.rejects(load, EmptyMapResponse);
  await assert.rejects(load, /Expected 4 bytes/);
  assert.ok(!entries.has(url));
  entries.set(url, new Response('bad'));
  assert.equal(new TextDecoder().decode(await load()), '1234');
  assert.equal(await entries.get(url).text(), '1234');
});
