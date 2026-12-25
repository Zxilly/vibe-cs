// Run against Watch3D's local Vite server with a fresh browser context.
import assert from 'node:assert/strict';
import { mkdir, mkdtemp, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { chromium } from 'playwright-core';

const [, , port = '5178', output, quality = 'high'] = process.argv;
const usage = 'node scripts/check-map-download.mjs [port] [output-directory] [high|ultra] (set CHROME_PATH for a custom browser)';
if (port === '--help') {
  console.log(usage);
  process.exit(0);
}
if (!/^\d+$/.test(port) || Number(port) < 1 || Number(port) > 65535 ||
    !['high', 'ultra'].includes(quality) || process.argv.length > 5) throw new Error(usage);

const out = output ?? await mkdtemp(join(tmpdir(), 'watch3d-download-'));
await mkdir(out, { recursive: true });
console.log(out);
const browser = await chromium.launch({
  executablePath: process.env.CHROME_PATH ?? chromium.executablePath(),
  headless: true,
  args: ['--enable-gpu', ...(process.platform === 'win32' ? ['--use-angle=d3d11'] : [])],
});

// Cache keys may include a revision. Only the actual wire URLs must be bare.
async function checkCache() {
  const paths = [];
  for (const name of await caches.keys()) {
    const cache = await caches.open(name);
    for (const request of await cache.keys()) {
      const path = new URL(request.url).pathname;
      if (!path.endsWith('.glbuf')) continue;
      const hit = await cache.match(request);
      const reader = hit?.body?.getReader();
      const chunk = await reader?.read();
      await reader?.cancel();
      if (!hit?.ok || !chunk?.value?.byteLength) throw new Error('Empty cached buffer: ' + request.url);
      paths.push(path);
    }
  }
  return paths;
}

const scene = '/de_nuke/scene.glbuf';
const detail = '/de_nuke/detail.glbuf';
const hd = /\/de_nuke\/hd-[a-f\d]+\.glbuf$/i;
const requests = [];
const errors = [];
let phase = 'opening Watch3D';
let injected = false;
let page;
try {
  page = await browser.newPage({ viewport: { width: 1280, height: 720 } });
  page.setDefaultTimeout(60000);
  page.on('pageerror', error => errors.push(error.message));
  await page.route(url => url.pathname.endsWith('.glbuf'), route => {
    const url = new URL(route.request().url());
    requests.push(url.href);
    // Emulate IDM on every query-bearing binary, plus a one-shot failure
    // of the first otherwise valid base download to exercise the retry UI.
    if (url.search) return route.fulfill({ status: 204 });
    if (!injected && url.pathname.endsWith(scene)) {
      injected = true;
      return route.fulfill({ status: 204 });
    }
    return route.continue();
  });

  // Expose the same local Vite modules as profile-renderer.mjs. All requests,
  // cache writes, error handling and retries go through production code.
  async function append(path, code) {
    await page.route('**/src/' + path + '.ts*', async route => {
      const response = await route.fetch();
      await route.fulfill({ response, body: await response.text() + '\n' + code });
    });
  }
  await append('store/useWatchStore', `
    window.store = useWatchStore;
    store.getState().setSelectedMapId('de_nuke');
    store.getState().setRenderQuality(${JSON.stringify(quality)});
  `);
  await append('renderer/ArenaScene', `
    const setMap = ArenaScene.prototype.setMap;
    ArenaScene.prototype.setMap = function (...args) {
      window.arena = this;
      return setMap.apply(this, args);
    };
  `);
  await page.goto('http://localhost:' + port + '/', { waitUntil: 'domcontentloaded' });
  phase = 'waiting for the HTTP 204 alert and IDM guidance';
  const alert = page.getByRole('alert');
  await alert.waitFor();
  assert.ok(injected, 'The first unversioned Nuke scene.glbuf request was never made');
  assert.match(await alert.innerText(), /IDM/i);
  assert.ok(!(await page.evaluate(checkCache)).some(path => path.endsWith(scene)), 'Failed scene was cached');
  await page.screenshot({ path: join(out, 'blocked.png') });

  phase = 'retrying the map through the visible button';
  const [response] = await Promise.all([
    page.waitForResponse(res => new URL(res.url()).pathname.endsWith(scene)),
    page.getByRole('button', { name: '重试加载', exact: true }).click(),
  ]);
  assert.equal(response.status(), 200, 'Retry did not return the Nuke scene');
  phase = 'waiting for Nuke geometry, detail images and the directional atlas';
  await page.waitForFunction(() => window.arena?.ready && arena.sandbox.detail?.textures.length);
  const images = await page.evaluate(() => {
    const { detail, effects } = arena.sandbox;
    const decoded = new Set(detail.textures.map(t => t.image).filter(image => image instanceof ImageBitmap));
    return { expected: detail.views.size, decoded: decoded.size, atlasWidth: effects.uDirectionTex.value.image.width };
  });
  assert.equal(images.decoded, images.expected, 'Incomplete detail texture set');
  assert.ok(images.atlasWidth > 1, 'Directional atlas is still a placeholder');
  await alert.waitFor({ state: 'detached' });

  phase = 'streaming high-resolution textures at Nuke B site';
  const before = requests.length;
  await page.evaluate(() => {
    store.getState().setFloorMode(0);
    const { rig, sandbox } = arena;
    rig.setCameraPreset('free');
    const target = sandbox.mapTransform.source2ToSandbox({ x: 720, y: -975, z: -735 });
    rig.controls.target.copy(target);
    rig.goal.position.setFromSphericalCoords(sandbox.mapTransform.scale * 370, 0.6, 0.32).add(target);
    rig.controls.update();
  });
  await page.waitForFunction(() => arena.sandbox.detail.stream?.resident.size > 0);
  const packs = requests.slice(before).filter(url => hd.test(new URL(url).pathname));
  assert.ok(packs.length, 'No HD pack requested after moving to B site');
  await page.screenshot({ path: join(out, 'recovered.png') });
  phase = 'checking Cache Storage after recovery';
  const cached = await page.evaluate(checkCache);
  for (const path of [scene, detail]) {
    assert.ok(cached.some(key => key.endsWith(path)), 'Missing recovered cache entry: ' + path);
  }
  assert.equal(await alert.count(), 0, 'Map load alert remained after recovery');
  assert.deepEqual(requests.filter(url => new URL(url).search), [], 'Query parameters on .glbuf requests');
  assert.deepEqual(errors, [], 'Unhandled browser errors');
  const report = { browser: browser.version(), quality, images, packs: packs.length, requests, cached };
  await writeFile(join(out, 'download.json'), JSON.stringify(report, null, 2));
  console.log('Nuke download and retry passed', { images, packs: packs.length, cached: cached.length });
} catch (error) {
  await page?.screenshot({ path: join(out, 'failure.png'), timeout: 5000 }).catch(() => {});
  console.error('Failed while ' + phase, { requests, errors });
  throw error;
} finally {
  await browser.close();
}
