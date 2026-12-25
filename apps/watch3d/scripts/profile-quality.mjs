// Profile the first presented frames of a real Medium ↔ High transition.
// Keep untouched rAF timings separate from the instrumented CPU/GPU pass.
import assert from 'node:assert/strict';
import { mkdir, mkdtemp, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { chromium } from 'playwright-core';
import { approachB, instrumentNuke } from './renderer-harness.mjs';

const [, , port = '5178', output] = process.argv;
const out = output ?? await mkdtemp(join(tmpdir(), 'watch3d-quality-'));
await mkdir(out, { recursive: true });
const browser = await chromium.launch({
  executablePath: process.env.CHROME_PATH ?? chromium.executablePath(),
  args: ['--enable-gpu', ...(process.platform === 'win32' ? ['--use-angle=d3d11'] : [])],
});
const report = { browser: browser.version(), samples: [], profiles: [], errors: [] };

async function change({ quality, profile }) {
  const { renderer, sandbox, post } = arena;
  const { backend } = renderer;
  const { device } = backend;
  const raf = () => new Promise(resolve => requestAnimationFrame(resolve));
  const totals = {}, undo = [], frames = [];
  const trace = (object, name) => {
    const original = object[name];
    const stat = totals[name] = { calls: 0, ms: 0 };
    object[name] = function (...args) {
      const t = performance.now();
      const result = original.apply(this, args);
      stat.calls++;
      stat.ms += performance.now() - t;
      return result;
    };
    undo.push(() => { object[name] = original; });
  };
  const gpu = profile && device.features.has('timestamp-query');
  await raf();
  if (profile) {
    trace(sandbox, 'setQuality');
    trace(post, 'render');
    trace(device.queue, 'copyExternalImageToTexture');
    trace(device, 'createRenderPipeline');
    trace(device, 'createTexture');
    trace(backend, 'generateMipmaps');
    trace(backend, 'updateTexture');
  }
  try {
    backend.trackTimestamp = gpu;
    const start = performance.now();
    let last = start;
    arena.setQuality(quality);
    const setter = performance.now() - start;
    do {
      await raf();
      const now = performance.now();
      frames.push(now - last);
      last = now;
      if (profile) break;
    } while (last - start < 720 || frames.length < 8);
    for (const restore of undo.splice(0)) restore();
    // Render-pass timestamps exclude texture transfers. Also record when
    // the first frame actually clears the queue, including earlier work.
    const submitted = profile && device.queue.onSubmittedWorkDone().then(() => performance.now() - start);
    const gpuMs = gpu ? await renderer.resolveTimestampsAsync() : undefined;
    const completedMs = profile ? await submitted : undefined;
    const sorted = frames.toSorted((a, b) => a - b);
    return { quality, setter, first: frames[0], max: sorted.at(-1), p95: sorted[Math.ceil(sorted.length * 0.95) - 1],
      gpuMs, completedMs, totals, frames, resolution: [renderer.domElement.width, renderer.domElement.height],
      shadow: arena.key.shadow.mapSize.x };
  } finally {
    backend.trackTimestamp = false;
    for (const restore of undo) restore();
  }
}

try {
  const page = await browser.newPage({ viewport: { width: 1280, height: 720 } });
  page.setDefaultTimeout(90000);
  page.on('pageerror', e => report.errors.push(e.message));
  page.on('console', msg => {
    if (msg.type() === 'error' || /GPUValidationError|GPUDeviceLost|Unable to (stream|load surface)/.test(msg.text()))
      report.errors.push(msg.text());
  });
  await instrumentNuke(page, 'high');
  await page.goto('http://localhost:' + Number(port) + '/', { waitUntil: 'domcontentloaded' });
  await page.waitForFunction(() => window.arena?.ready && arena.sandbox.detail?.textures.length);
  await page.evaluate(() => arena.sandbox.pending);
  await page.evaluate(() => arena.setFloorMode(0));
  await page.evaluate(approachB);
  async function settle() {
    await page.waitForFunction(() => {
      const stream = arena.sandbox.detail.stream;
      return stream?.wanted.size && stream.settled && [...stream.wanted].every(e => stream.resident.has(e))
        && arena.rig.focusDistance / arena.sandbox.mapTransform.scale < 371;
    });
    await page.waitForTimeout(300);
  }
  await settle();
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Profiler.enable');
  await cdp.send('Profiler.setSamplingInterval', { interval: 200 });
  for (let i = 0; i < 4; i++) {
    const profile = i === 3;
    for (const quality of ['medium', 'high']) {
      if (profile) await cdp.send('Profiler.start');
      const sample = await page.evaluate(change, { quality, profile });
      if (profile) {
        const result = await cdp.send('Profiler.stop');
        await writeFile(join(out, quality + '.cpuprofile'), JSON.stringify(result.profile));
        report.profiles.push(sample);
      } else report.samples.push(sample);
      const { frames, ...summary } = sample;
      console.log(i, summary);
      if (quality === 'high') await settle();
      else await page.waitForTimeout(500);
    }
  }
  assert.deepEqual(report.errors, []);
} finally {
  await browser.close();
  await writeFile(join(out, 'quality.json'), JSON.stringify(report, null, 2));
}
