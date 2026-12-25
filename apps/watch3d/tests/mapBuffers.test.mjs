import assert from 'node:assert/strict';
import test from 'node:test';
import { EmptyMapResponse, fetchCachedBuffer } from '../src/renderer/mapBuffers.ts';

const origin = 'https://example.org/maps/de_nuke/';
const entries = new Map();
const cache = {
  async match(key) { return entries.get(key.href)?.clone(); },
  async put(key, response) { entries.set(key.href, response); },
};
globalThis.caches = { open: async () => cache };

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
