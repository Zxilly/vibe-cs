// With a supplied artifacts/watch3d-animations folder, exercise the same
// reader, GLTFLoader and mixer used by the player in a real browser.
import assert from 'node:assert/strict';
import { chromium } from 'playwright-core';
import { createServer } from 'vite';

const server = await createServer({ server: { host: '127.0.0.1', port: 0, hmr: false, watch: null } });
await server.listen();
const browser = await chromium.launch({ channel: 'chrome' });
try {
  const root = server.resolvedUrls.local[0];
  const response = await fetch(root + '__watch3d-rigs/manifest.json');
  assert.ok(response.ok, 'Provide artifacts/watch3d-animations/manifest.json and its GLBs');
  const manifest = await response.json();
  const page = await browser.newPage();
  const errors = [], loads = [];
  page.on('pageerror', error => errors.push(error.message));
  page.on('console', message => { if (message.type() === 'error') errors.push(message.text()); });
  page.on('request', request => {
    if (request.url().includes('/__watch3d-rigs/') && !request.url().endsWith('/appearance')) {
      loads.push(request.url().split('/').at(-1));
    }
  });
  await page.route(root + 'rig-check', route => route.fulfill({ contentType: 'text/html', body: '<!doctype html>' }));
  await page.goto(root + 'rig-check');
  const stats = await page.evaluate(async keys => {
    const { fetchDefaultRig } = await import('/src/renderer/viewmodel/rigPack.ts');
    const { RigSelection } = await import('/src/renderer/viewmodel/RigSelection.ts');
    const { ViewModel } = await import('/src/renderer/viewmodel/ViewModel.ts');
    const { signal } = new AbortController();
    const totals = {};
    if (await fetchDefaultRig('missing', signal)) throw new Error('Unexpected model');
    const selection = new RigSelection(() => undefined);
    const view = new ViewModel(selection);
    const frame = { tick: 12, tickRate: 64, matchTimeSec: 12 / 64 };
    const show = (activeWeapon, isScoped = false) =>
      view.update(16 / 9, frame, { activeWeapon, alive: true, isScoped, team: 'CT' }, 'player');
    if (show(keys[0])) throw new Error('Rendered a weapon without its model');
    for (const key of keys) {
      const rig = await fetchDefaultRig(key, signal);
      if (!rig?.clips.includes('idle')) throw new Error('Missing idle for ' + key);
      selection.set(key, rig);
      try {
        if (show(key, true) || !show(key) || !view.scene.getObjectById(rig.model.id)) {
          throw new Error('Failed to show the supplied model after unscoping ' + key);
        }
        for (const kind of rig.clips) {
          totals[kind] = (totals[kind] ?? 0) + 1;
          const weaponAction = kind === 'idle' ? undefined : { kind, startTick: 0 };
          rig.pose(frame, { alive: true, activeWeapon: key, ammo: 10, weaponAction });
          rig.model.updateMatrixWorld(true);
          rig.model.traverse(node => {
            if (node.isBone && !node.matrixWorld.elements.every(Number.isFinite)) {
              throw new Error([key, kind, node.name].join(' '));
            }
          });
        }
        if (show('missing') || rig.model.parent) throw new Error('Stale model after switching from ' + key);
      } finally {
        selection.set(key, null);
      }
    }
    view.dispose();
    return totals;
  }, Object.keys(manifest.weapons));
  assert.deepEqual(errors, []);
  assert.deepEqual(loads, ['manifest.json', ...Object.values(manifest.weapons).map(entry => entry.file)]);
  console.log('PASS local model index and per-weapon GLB sampling', stats);
} finally {
  await browser.close();
  await server.close();
}
