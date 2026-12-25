// Run against a local Watch3D Vite server, including an unmodified baseline.
// pnpm run profile [port] [output-directory] [quality]  (set CHROME_PATH for a custom browser)
import { mkdir, mkdtemp, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { chromium } from 'playwright-core';

const [, , port = '5178', output, quality = 'medium'] = process.argv;
if (!['low', 'medium', 'high', 'ultra'].includes(quality)) throw new Error('Unknown render quality: ' + quality);
const out = output ?? await mkdtemp(join(tmpdir(), 'watch3d-'));
await mkdir(out, { recursive: true });
console.log(out);
const browser = await chromium.launch({
  executablePath: process.env.CHROME_PATH ?? chromium.executablePath(),
  headless: true,
  args: ['--disable-frame-rate-limit', '--disable-gpu-vsync', '--enable-gpu',
    ...(process.platform === 'win32' ? ['--use-angle=d3d11'] : [])],
});

try {
  const page = await browser.newPage({ viewport: { width: 1280, height: 720 } });
  const failures = [];
  const packs = new Set();
  let streamedBytes = 0;
  page.on('response', response => {
    if (/\/hd-[\da-f]+\.glbuf$/i.test(response.url()) && response.ok()) {
      packs.add(response.url());
      streamedBytes += Number(response.headers()['content-length'] || 0);
    }
  });
  page.on('pageerror', err => failures.push(err.message));
  page.on('console', msg => {
    if (msg.type() === 'error' || /GPUValidationError|GPUDeviceLost/.test(msg.text())) failures.push(msg.text());
  });
  // Instrument the modules in this browser only. No profiling hooks ship.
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
  await page.goto('http://localhost:' + Number(port) + '/', { waitUntil: 'domcontentloaded' });
  await page.waitForFunction(() => window.arena?.ready);
  await page.keyboard.press('2');
  await page.evaluate(() => arena.sandbox.pending);
  const adapter = await page.evaluate(async quality => {
    if (!arena.renderer.backend.isWebGPUBackend || !arena.sandbox.detail)
      throw new Error('Expected WebGPU and a complete Nuke load');
    if (quality !== 'low' && !arena.sandbox.detail.textures.length)
      throw new Error('Expected Nuke detail textures');
    if (store.getState().renderQuality !== quality) throw new Error('Unexpected quality preset');
    const { vendor, architecture } = (await navigator.gpu.requestAdapter()).info;
    const direction = arena.sandbox.effects.uDirectionTex.value.image;
    const { width, height } = arena.renderer.domElement;
    return { vendor, architecture, directionalAtlas: [direction.width, direction.height],
      drawingBuffer: [width, height], shadowSize: arena.key.shadow.mapSize.x };
  }, quality);
  const report = { adapter, browser: browser.version(), quality };
  await page.evaluate(() => {
    const players = Array.from({ length: 10 }, (_, i) => ({
      id: String(i), slot: i, name: 'Player ' + (i + 1), team: i < 5 ? 'CT' : 'T',
      position: { x: 325 + i % 5 * 162, y: -930 - Math.floor(i / 5) * 130, z: i % 2 ? -768 : -416 },
      yaw: i * 36, pitch: 0, health: 85, armor: 100, hasHelmet: true, hasDefuser: false, hasBomb: i === 5,
      alive: true, activeWeapon: i < 5 ? 'weapon_m4a1' : 'weapon_ak47', money: 3800, kills: 0, deaths: 0,
      assists: 0, flashDuration: 0, isScoped: false, isDucking: i === 2, isPlanting: false,
      isDefusing: false, isShooting: false,
    }));
    window.fixture = {
      players, tick: 640, tickRate: 64, matchTimeSec: 10, serverTimeMs: 0, grenades: [], infernos: [],
      smokes: [{ id: 's', position: { x: 780, y: -1150, z: -416 }, radius: 144, opacity: 1,
        startTick: 480, endTick: 1650, team: 'T' }],
      tracers: [], bomb: null, score: { ...store.getState().matchScore, mapName: 'de_nuke' },
    };
    window.advance = step => {
      const t = step / 64;
      players[2].position.x = 650 + 150 * Math.sin(t * 3);
      arena.pushFrame({ ...fixture, tick: 640 + step, matchTimeSec: 10 + t });
    };
    window.sample = (n, active, warmup = 40) => new Promise(resolve => {
      let i = -warmup, last = performance.now();
      const samples = [];
      function step() {
        const now = performance.now();
        if (i >= 0) samples.push(now - last);
        last = now;
        if (active) advance(i + warmup);
        if (++i < n) requestAnimationFrame(step);
        else resolve(samples);
      }
      requestAnimationFrame(step);
    });
  });

  // Resolve timestamp queries separately from the animation interval test.
  // Each sample covers all timestamped render passes in one renderer frame.
  async function gpuTimes(active, firstStep) {
    return page.evaluate(async ([moving, start]) => {
      const { renderer } = arena;
      const { backend } = renderer;
      if (!backend.device.features.has('timestamp-query')) return;
      const values = [];
      backend.trackTimestamp = true;
      try {
        for (let i = 0; i < 36; i++) {
          // Keep moving through timestamp sampling so the actor shadow
          // pass isn't accidentally measured with a frozen pose.
          if (moving) advance(start + i);
          await new Promise(resolve => requestAnimationFrame(resolve));
          const ms = await renderer.resolveTimestampsAsync();
          if (ms > 0) values.push(ms);
        }
      } finally {
        backend.trackTimestamp = false;
      }
      return values;
    }, [active, firstStep]);
  }

  async function measure(label, active, warmup = 40) {
    const samples = await page.evaluate(([moving, skip]) => sample(240, moving, skip), [active, warmup]);
    const sorted = samples.toSorted((a, b) => a - b);
    const mean = samples.reduce((a, b) => a + b) / samples.length;
    const summary = { mean, p50: sorted[119], p95: sorted[227], max: sorted.at(-1), fps: 1000 / mean,
      slowFrames: samples.filter(ms => ms > 1000 / 60).length, packs: packs.size, streamedBytes };
    const gpu = warmup ? await gpuTimes(active, warmup + samples.length) : undefined;
    const gpuMedian = gpu?.length ? gpu.toSorted((a, b) => a - b)[Math.floor(gpu.length / 2)] : undefined;
    console.log(label, summary, { gpuMedian });
    report[label] = { ...summary, samples, gpu, gpuMedian };
    await page.screenshot({ path: join(out, label + '.png') });
  }
  await page.waitForTimeout(2300);
  await measure('static', false);
  await page.evaluate(() => {
    arena.pushFrame(fixture);
    store.getState().setCurrentFrame(fixture);
  });
  await page.waitForTimeout(3800);
  await measure('action', true);
  // CPU sampling is deliberately separate from the frame timing runs.
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Profiler.enable');
  await cdp.send('Profiler.setSamplingInterval', { interval: 200 });
  await cdp.send('Profiler.start');
  await page.evaluate(() => sample(180, true));
  const { profile } = await cdp.send('Profiler.stop');
  await writeFile(join(out, 'action.cpuprofile'), JSON.stringify(profile));
  // Measure actual queue uploads independently of frame timing and CPU samples.
  report.uploads = await page.evaluate(async () => {
    const queue = arena.renderer.backend.device.queue;
    const write = queue.writeBuffer;
    let calls = 0, bytes = 0;
    queue.writeBuffer = function (buffer, offset, data, start = 0, count) {
      const elementSize = data.BYTES_PER_ELEMENT ?? 1;
      calls++;
      bytes += count === undefined ? data.byteLength - start * elementSize : count * elementSize;
      return write.apply(this, arguments);
    };
    try {
      const frames = 104;
      await sample(frames, true, 0);
      return { callsPerFrame: calls / frames, bytesPerFrame: bytes / frames };
    } finally {
      delete queue.writeBuffer;
    }
  });
  console.log('adapter', adapter, 'uploads', report.uploads);
  if (await page.evaluate(() => store.getState().floors?.length === 2)) {
    await page.keyboard.press('4');
    await page.keyboard.press('[');
    await page.waitForTimeout(2000);
    if (await page.evaluate(() => arena.tactical.frame.players.length !== 5)) throw new Error('Wrong lower slice');
    await measure('lower', true);
    // Walk the camera down to the B site. Sample the transition too, so
    // texture uploads and any pipeline rebuilds cannot hide in the warmup.
    await page.evaluate(() => {
      const { rig, sandbox } = arena;
      rig.setCameraPreset('free');
      const target = sandbox.mapTransform.source2ToSandbox({ x: 720, y: -975, z: -735 });
      rig.controls.target.copy(target);
      rig.goal.position.setFromSphericalCoords(sandbox.mapTransform.scale * 370, 0.6, 0.32).add(target);
      rig.controls.update();
    });
    await measure('approach', true, 0);
    await page.waitForTimeout(2100);
    await measure('close', true);
  }
  if (failures.length) throw new Error(failures.slice(0, 3).join('\n'));
  await writeFile(join(out, 'timing.json'), JSON.stringify(report, null, 2));
} finally {
  await browser.close();
}
