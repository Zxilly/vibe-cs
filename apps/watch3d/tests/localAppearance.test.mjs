import assert from 'node:assert/strict';
import { once } from 'node:events';
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { findGame, localAppearance } from '../scripts/local-appearance.ts';
import { localRigs } from '../scripts/local-rigs.ts';

const stub = fileURLToPath(new URL('./fixtures/appearance.mjs', import.meta.url));
const available = () => localAppearance(process.execPath, async () => stub);

async function listen(t, handler) {
  const server = createServer(handler);
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  const origin = 'http://127.0.0.1:' + server.address().port;
  return {
    get: headers => fetch(origin + '/appearance', { headers }),
    post: (body, headers, signal) => fetch(origin + '/appearance', {
      method: 'POST', body, signal, headers: { origin, 'Content-Type': 'application/json', ...headers },
    }),
  };
}

test('dev and preview restrict the local model and appearance service to this loopback origin', async t => {
  for (const configure of [localRigs().configureServer, localRigs().configurePreviewServer]) {
    let handler;
    configure({ middlewares: { use(route, callback) {
      assert.equal(route, '/__watch3d-rigs');
      handler = callback;
    } } });
    const { get, post } = await listen(t, handler);
    const probe = await get();
    assert.equal(probe.status, 200);
    const info = await probe.json();
    assert.deepEqual(Object.keys(info), ['available']);
    assert.equal(typeof info.available, 'boolean');
    assert.match(probe.headers.get('cache-control'), /no-store/);
    assert.equal(probe.headers.get('cross-origin-resource-policy'), 'same-origin');
    assert.equal((await get({ origin: 'https://elsewhere.invalid' })).status, 403);
    assert.equal((await post('{}', { origin: 'http://localhost:9' })).status, 403);
    assert.equal((await post('{}', { origin: 'null' })).status, 403);
  }
});

test('a Steam library with spaces is resolved through libraryfolders.vdf only if the VPK exists', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'watch3d-steam-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const library = join(dir, 'another library');
  const game = join(library, 'steamapps/common/Counter-Strike Global Offensive');
  await mkdir(join(dir, 'steamapps'));
  await mkdir(join(game, 'game/csgo'), { recursive: true });
  await writeFile(join(dir, 'steamapps/libraryfolders.vdf'),
    '"libraryfolders" { "0" { "path" ' + JSON.stringify(library) + ' } }');
  assert.equal(await findGame([dir]), undefined);
  await writeFile(join(game, 'game/csgo/pak01_dir.vpk'), '');
  assert.equal(await findGame([dir]), game);
});

test('an absent helper or installation leaves local GLB playback available without cosmetics', async t => {
  for (const handler of [localAppearance(stub + '.missing'), localAppearance(process.execPath, async () => undefined)]) {
    const { get, post } = await listen(t, handler);
    assert.deepEqual(await (await get()).json(), { available: false });
    assert.equal((await post('{}')).status, 204);
  }
});

test('only bounded JSON is piped to the helper, whose binary stdout streams without stderr or paths', async t => {
  const { get, post } = await listen(t, available());
  assert.deepEqual(await (await get()).json(), { available: true });
  assert.equal((await post('{}', { 'Content-Type': 'text/plain' })).status, 415);
  assert.equal((await post('{')).status, 400);
  assert.equal((await post('{}'.padEnd(4097))).status, 413);
  const body = '{"kind":"gloves","item":5034}'.padEnd(4096);
  const response = await post(body, { 'Content-Type': 'application/json; charset=utf-8' });
  assert.equal(response.status, 200);
  assert.equal(response.headers.get('content-type'), 'application/octet-stream');
  assert.deepEqual(Buffer.from(await response.arrayBuffer()), Buffer.concat([Buffer.from([0, 255, 0]), Buffer.from(body)]));
  const failed = await post('{"fail":true}');
  assert.equal(failed.status, 502);
  assert.equal(await failed.text(), '');
});

test('two live streams occupy both helper slots until one client disconnects', async t => {
  const { post } = await listen(t, available());
  const first = new AbortController(), second = new AbortController();
  const start = async controller => {
    const response = await post('{"wait":true}', {}, controller.signal);
    const part = await response.body.getReader().read();
    assert.equal(Buffer.from(part.value).toString(), 'started');
  };
  await Promise.all([start(first), start(second)]);
  let resolved = false;
  const pending = post('{}', {}, AbortSignal.timeout(3000)).then(r => { resolved = true; return r; });
  await new Promise(resolve => setTimeout(resolve, 250));
  assert.equal(resolved, false);
  first.abort();
  assert.equal((await pending).status, 200);
  second.abort();
});
