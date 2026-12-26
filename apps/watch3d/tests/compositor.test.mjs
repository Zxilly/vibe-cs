import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { setImmediate as flush } from 'node:timers/promises';
import test from 'node:test';
import { Compositor } from '../src/renderer/viewmodel/compositor.ts';
import { HostedSource } from '../src/renderer/viewmodel/sourceAssets.ts';
import { parseCatalog } from '../src/renderer/viewmodel/equipment.ts';

function stub(t, name, value) {
  const previous = Object.getOwnPropertyDescriptor(globalThis, name);
  Object.defineProperty(globalThis, name, { value, configurable: true });
  t.after(() => {
    if (previous) Object.defineProperty(globalThis, name, previous);
    else delete globalThis[name];
  });
}

test('source catalog is keyed by resource, and downloads are verified and shared between look requests', t => {
  const schema = 'scripts/items/items_game.txt';
  const data = Buffer.alloc(131077, 88);
  const item = { id: createHash('sha256').update(data).digest('hex'), size: data.length };
  const index = parseCatalog('sources', { [schema]: item, 'materials/test.vtex_c': item });
  for (const key of ['../path', 'http://site', '/file', 'a//b', 'a\\b', 'Uppercase']) {
    assert.throws(() => parseCatalog('sources', { [schema]: item, [key]: item }));
  }
  assert.throws(() => parseCatalog('sources', { 'materials/test.vtex_c': item }));
  const urls = [];
  let status = 500, response = data;
  stub(t, 'XMLHttpRequest', class {
    open(method, url, async) {
      assert.equal(method, 'GET');
      assert.equal(async, false);
      urls.push(url);
    }
    send() {
      this.status = status;
      this.response = response;
    }
  });
  const source = new HostedSource('https://example.test', index);
  assert.equal(source.read('not-in-index'), undefined);
  assert.throws(() => source.read(schema), /HTTP 500/);
  status = 200;
  response = Buffer.alloc(4);
  assert.throws(() => source.read(schema), /size/);
  response = Buffer.alloc(item.size);
  assert.throws(() => source.read(schema), /digest/);
  response = data;
  const bytes = source.read(schema);
  assert.deepEqual(Buffer.from(bytes), data);
  assert.equal(source.read('Materials/Test.vtex_c'), bytes);
  assert.deepEqual(urls, Array(4).fill('https://example.test/sources/' + item.id + '.glbuf'));
});

function start(t) {
  const requests = [];
  let worker;
  stub(t, 'Worker', class {
    constructor() { worker = this; }
    postMessage(data) { requests.push(data); }
    terminate() { this.closed = true; }
  });
  const client = new Compositor();
  t.after(() => client.dispose());
  return { client, worker, requests, send: data => worker.onmessage({ data }) };
}

test('stale renders cannot reach the active weapon or accumulate on the worker queue', async t => {
  const { client, requests, send } = start(t);
  const a = new AbortController(), b = new AbortController(), c = new AbortController();
  const first = client.render('active', a.signal);
  const queued = client.render('soon stale', b.signal);
  const last = client.render('new POV', c.signal);
  send({ ready: true });
  await flush();
  assert.deepEqual(requests, [{ files: undefined }, 'active']);
  a.abort();
  b.abort();
  const cancelled = Promise.all([first, queued].map(p => assert.rejects(p, { name: 'AbortError' })));
  send({ buffer: new ArrayBuffer(1) });
  await cancelled;
  await flush();
  assert.deepEqual(requests.slice(1), ['active', 'new POV']);
  const buffer = new ArrayBuffer(2);
  send({ buffer });
  assert.equal(await last, buffer);
});

test('missing materials are recoverable, while worker traps reject all waiting jobs', async t => {
  const { client, worker, send } = start(t);
  const { signal } = new AbortController();
  send({ ready: true });
  await client.ready;
  const missing = client.render('bad schema', signal);
  await flush();
  send({ error: 'no such kit' });
  await assert.rejects(missing, /no such kit/);
  assert.equal(client.closed, false);
  const waiting = [client.render('weapon', signal), client.render('gloves', signal)];
  await flush();
  send({ error: 'trap', fatal: true });
  await Promise.all(waiting.map(p => assert.rejects(p, /trap/)));
  assert.ok(worker.closed && client.closed);
});

test('unloading during initialization settles all outstanding promises', async t => {
  const { client, worker } = start(t);
  const request = client.render('gloves', new AbortController().signal);
  client.dispose();
  await assert.rejects(client.ready, /closed/);
  await assert.rejects(request, /closed/);
  assert.ok(worker.closed);
});
