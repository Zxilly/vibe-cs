// No game data required. Reuse one geometry so shader-cache and binding
// mistakes show up when swapping paint kits or gloves between draws.
import assert from 'node:assert/strict';
import { chromium } from 'playwright-core';
import { createServer } from 'vite';

const server = await createServer({
  server: { host: '127.0.0.1', port: 0, hmr: false, watch: null },
  plugins: [{
    name: 'lighting-check',
    resolveId: id => id === '/test-three.js' ? id : null,
    load: id => id === '/test-three.js' ? "export * from 'three/webgpu'" : null,
  }],
});
await server.listen();
const browser = await chromium.launch({ channel: 'chrome', args: ['--enable-unsafe-webgpu'] });
try {
  const root = server.resolvedUrls.local[0];
  for (const forceWebGL of [false, true]) {
    const page = await browser.newPage();
    const errors = [];
    page.on('pageerror', err => errors.push(err.message));
    page.on('console', m => { if (m.type() === 'error') errors.push(m.text()); });
    await page.route(root + 'check-lighting.html', route => route.fulfill({ contentType: 'text/html', body: '<!doctype html>' }));
    await page.goto(root + 'check-lighting.html');
    const { gpu, samples } = await page.evaluate(async forceWebGL => {
      const T = await import('/test-three.js');
      const { equipmentLighting, sunRoughness } = await import('/src/renderer/viewmodel/equipmentLighting.ts');
      const { finishMaterial, stickerSunView } = await import('/src/renderer/viewmodel/stickerFinish.ts');
      const renderer = new T.WebGPURenderer({ forceWebGL });
      await renderer.init();
      const target = new T.RenderTarget(64, 64);
      renderer.setRenderTarget(target);
      const scene = new T.Scene(), camera = new T.PerspectiveCamera(40, 1, .1, 2);
      camera.position.z = 1;
      const sun = new T.DirectionalLight(0xffffff, 2.5);
      sun.position.set(.35, .29, 1);
      const plane = new T.Mesh(new T.PlaneGeometry(1, 1));
      plane.geometry.computeTangents();
      scene.add(sun, new T.HemisphereLight(0xffffff, 0x888888, .6), plane);
      sunRoughness.value = .04;
      function tex(...rgba) {
        const bytes = new Uint8Array(8 * 8 * 4);
        for (let offset = 0; offset < bytes.length; offset += 4) bytes.set(rgba, offset);
        const map = new T.DataTexture(bytes, 8, 8);
        map.needsUpdate = true;
        return map;
      }
      async function sample(weaponBias, pearlescence, coverage, angle, mixed = false) {
        const orm = tex(255, 120, 16, coverage);
        const mat = new T.MeshStandardNodeMaterial({
          map: tex(80, 40, 18, 255), normalMap: tex(128, 128, 255, 255),
          aoMap: orm, metalnessMap: orm, roughnessMap: orm, metalness: 1, roughness: 1,
        });
        if (angle !== undefined) {
          stickerSunView.set(Math.sqrt(1 - angle ** 2), 0, angle);
          const atlas = { size: [8, 8], tiles: [[0, 0, 8, 8]] };
          const spectrum = tex(255, 32, 32, 255);
          for (let i = 0; i < 64; i++) if (i % 8 >= 4) spectrum.image.data.set([32, 255, 32], i * 4);
          const maps = [tex(255, 63, 63, 123), spectrum];
          const holo = { mask: 0, color: 0, crop: [0, 0, 8, 8], boost: 1, levels: [.1, 1, .7],
            kind: 'holo', factor: 63, clamp: true };
          const glitter = { ...holo, kind: 'glitter', normal: 0, scale: 2.5, fit: true };
          const layers = mixed ? [holo, glitter, holo, holo, glitter] : [holo];
          finishMaterial({ finish: { data: atlas, colors: atlas, layers } }, () => maps.shift(), mat);
        }
        const sheen = weaponBias == null ? [1, 1, 1, .667] : null;
        equipmentLighting(mat, { weaponBias, pearlescence, sheen });
        plane.material = mat;
        renderer.render(scene, camera);
        return Array.from(await renderer.readRenderTargetPixelsAsync(target, 40, 32, 1, 1)).slice(0, 3);
      }
      const samples = [
        await sample(2, 0, 0), await sample(2, 20, 255), await sample(2, 20, 0),
        await sample(null, 0, 255), await sample(null, 0, 0), await sample(null, 0, 255),
        await sample(2, 0, 0, 0), await sample(2, 0, 0, .5), await sample(2, 0, 0, .5, true),
      ];
      const gpu = !!renderer.backend.isWebGPUBackend;
      target.dispose();
      renderer.dispose();
      return { gpu, samples };
    }, forceWebGL);
    await page.close();
    assert.deepEqual(errors, []);
    assert.equal(gpu, !forceWebGL);
    const [base, pearl, exposed, cloth, leather, repeat, red, green, combined] = samples;
    assert.notDeepEqual(pearl, base);
    assert.deepEqual(exposed, base);
    assert.notDeepEqual(cloth, leather);
    assert.deepEqual(repeat, cloth);
    assert.ok(red[0] > green[0] && green[1] > red[1]);
    assert.ok(combined[1] > green[1]);
    console.log('PASS', gpu ? 'WebGPU' : 'WebGL', 'paint, cloth, hologram and repeated draw bindings');
  }
} finally {
  await browser.close();
  await server.close();
}
