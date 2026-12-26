import assert from 'node:assert/strict';
import { once } from 'node:events';
import { createServer } from 'node:http';
import test from 'node:test';
import { localRigs } from '../scripts/local-rigs.ts';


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

test('dev and preview restrict the model downloads to loopback and expose no local renderer', async t => {
  for (const configure of [localRigs().configureServer, localRigs().configurePreviewServer]) {
    let handler;
    configure({ middlewares: { use(route, callback) {
      assert.equal(route, '/__watch3d-rigs');
      handler = callback;
    } } });
    const { get, post } = await listen(t, handler);
    const probe = await get();
    assert.equal(probe.status, 404);
    assert.equal((await post('{}')).status, 405);
    assert.match(probe.headers.get('cache-control'), /no-store/);
    assert.equal(probe.headers.get('cross-origin-resource-policy'), 'same-origin');
    assert.equal((await get({ origin: 'https://elsewhere.invalid' })).status, 403);
    assert.equal((await post('{}', { origin: 'http://localhost:9' })).status, 403);
    assert.equal((await post('{}', { origin: 'null' })).status, 403);
  }
});
