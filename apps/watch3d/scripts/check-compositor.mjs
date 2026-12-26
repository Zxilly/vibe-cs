// Optional end-to-end test. Supply a CS2 game/csgo folder to Chromium.
// No HTTP upload, file copying or on-disk render output.
import assert from 'node:assert/strict';
import { resolve } from 'node:path';
import { createServer } from 'vite';
import { chromium } from 'playwright-core';

const [folder] = process.argv.slice(2);
if (!folder) throw Error('Usage: node scripts/check-compositor.mjs <game/csgo>');
const server = await createServer({
  cacheDir: '.vite/check-compositor',
  server: { host: '127.0.0.1', port: 0, hmr: false, watch: null },
});
await server.listen();
const browser = await chromium.launch({ channel: 'chrome' });
try {
  const origin = server.resolvedUrls.local[0];
  const page = await browser.newPage();
  const unexpected = [];
  await page.route('**/*', route => {
    const req = route.request();
    if (!req.url().startsWith(origin) || req.method() !== 'GET') {
      unexpected.push([req.method(), req.url()]);
      return route.abort();
    }
    if (req.url() === origin + 'check') {
      return route.fulfill({ contentType: 'text/html', body: '<input type=file webkitdirectory multiple>' });
    }
    return route.continue();
  });
  await page.goto(origin + 'check');
  await page.locator('input').setInputFiles(resolve(folder), { timeout: 90_000 });
  const results = await page.evaluate(async () => {
    const { selectVpkFiles } = await import('/src/renderer/viewmodel/vpkSource.ts');
    const { Compositor } = await import('/src/renderer/viewmodel/compositor.ts');
    const { AppearanceMesh } = await import('/src/renderer/viewmodel/appearanceMesh.ts');
    const { weaponLook, gloveLook } = await import('/src/renderer/viewmodel/lookKey.ts');
    const { fetchDefaultRig } = await import('/src/renderer/viewmodel/rigPack.ts');
    const worker = new Compositor(selectVpkFiles(document.querySelector('input').files));
    const { signal } = new AbortController();
    await worker.ready;
    const rig = await fetchDefaultRig('ak47', signal);
    if (!rig) throw Error('Provide the animation pack under artifacts/watch3d-animations');
    const results = {};
    async function run(label, request, part = 'Weapon') {
      const start = performance.now();
      const bytes = await worker.render(request, signal);
      const ms = Math.round(performance.now() - start);
      const mesh = new AppearanceMesh(bytes);
      if (!mesh.attach(rig.model, part)) throw Error('Incompatible skeleton: ' + label);
      const digest = await crypto.subtle.digest('SHA-256', bytes);
      const hash = Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, '0')).join('');
      results[label] = { ms, bytes: bytes.byteLength, hash, charm: !!mesh.charm };
      mesh.dispose();
    }
    const player = { weaponDefIndex: 7, paintKit: 44, paintSeed: 790, paintWear: 0.17 };
    const sticker = { slot: 0, schemaSlot: 0, id: 60, wear: 0, scale: 1, rotation: 0, offsetX: 0, offsetY: 0 };
    const redline = {
      weaponDefIndex: 7, paintKit: 282, paintSeed: 583, paintWear: 0.2857091426849365,
      stickers: Array.from({ length: 4 }, (_, i) => ({ ...sticker, slot: i, schemaSlot: i })),
      charm: { id: 37, seed: 0, stickerId: 1771, anchor: [6.55, 0.77, 1.18] },
    };
    try {
      await run('redline', weaponLook(redline));
      redline.stickers[0].offsetX = -0.08;
      await run('moved', weaponLook(redline));
      await run('gloves', gloveLook({
        team: 'CT', gloves: { defIndex: 5034, paintKit: 10063, seed: 587, wear: 0.13852656 },
      }), 'Arms');
      await run('pattern', weaponLook(player));
      await run('seed', weaponLook({ ...player, paintSeed: 791 }));
      await run('wear', weaponLook({ ...player, paintWear: 0.174 }));
      await run('repeat', weaponLook(player));
      return results;
    } finally {
      worker.dispose();
      rig.dispose();
    }
  });
  console.table(Object.entries(results).map(([name, r]) => ({ name, ...r, hash: r.hash.slice(0, 14) })));
  assert.deepEqual(unexpected, []);
  assert.ok(results.redline.charm && results.moved.charm);
  assert.notEqual(results.redline.hash, results.moved.hash);
  assert.notEqual(results.pattern.hash, results.seed.hash);
  assert.notEqual(results.pattern.hash, results.wear.hash);
  assert.equal(results.pattern.hash, results.repeat.hash);
} finally {
  await browser.close();
  await server.close();
}
