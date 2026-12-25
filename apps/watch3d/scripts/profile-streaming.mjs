// Run against local Vite. Only the new Chromium context is throttled.
import assert from 'node:assert/strict';
import { mkdir, mkdtemp, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium } from 'playwright-core';
import { approachB, instrumentNuke } from './renderer-harness.mjs';
import { centerDetail } from './center-detail.mjs';

const [, , port = '5178', output] = process.argv;
const out = output ?? await mkdtemp(join(tmpdir(), 'watch3d-stream-'));
await mkdir(out, { recursive: true });
console.log(out);
const browser = await chromium.launch({
  executablePath: process.env.CHROME_PATH ?? chromium.executablePath(),
  args: ['--enable-gpu', ...(process.platform === 'win32' ? ['--use-angle=d3d11'] : [])],
});
const report = { browser: browser.version(), tests: [], errors: [], requests: [] };
let phase = 'wide';
let page;

// A network abort must reach Chromium, not just disappear from the JS queue.
async function until(condition, description) {
  const deadline = Date.now() + 10000;
  while (!condition()) {
    if (Date.now() > deadline) throw Error('Timed out waiting for ' + description);
    await delay(20);
  }
}

function recordRequests(cdp) {
  const inflight = new Map();
  cdp.on('Network.requestWillBeSent', ({ requestId, request, timestamp }) => {
    const file = new URL(request.url).pathname.split('/').at(-1);
    const pack = /^hd-[a-f0-9]+\.glbuf$/.test(file);
    if (!pack && file !== 'quality.glbuf') return;
    const item = { phase, file, pack, range: request.headers.Range, start: timestamp * 1000, received: 0 };
    report.requests.push(item);
    inflight.set(requestId, item);
  });
  cdp.on('Network.dataReceived', ({ requestId, dataLength }) => {
    const item = inflight.get(requestId);
    if (item) item.received += dataLength;
  });
  cdp.on('Network.responseReceived', ({ requestId, response, timestamp }) => {
    const item = inflight.get(requestId);
    if (item) Object.assign(item, { status: response.status, ttfb: timestamp * 1000 - item.start });
  });
  for (const event of ['loadingFinished', 'loadingFailed']) {
    cdp.on('Network.' + event, ({ requestId, timestamp, errorText }) => {
      const item = inflight.get(requestId);
      if (!item) return;
      Object.assign(item, { duration: timestamp * 1000 - item.start, error: errorText });
      inflight.delete(requestId);
    });
  }
}

// Sample the actual material bindings and frame loop. Starting a fetch or
// decoding an image does not mean it has been installed on the visible mesh.
function startSample() {
  const start = performance.now();
  const times = [], promotions = [];
  let last = start, peakActive = 0, peakReady = 0, peakBytes = 0, count = 0, firstFrames, raf;
  const seen = new WeakSet();
  function frame() {
    const now = performance.now();
    times.push(now - last);
    last = now;
    const stream = arena.sandbox.detail.stream;
    if (stream) {
      peakActive = Math.max(peakActive, stream.active.size);
      peakReady = Math.max(peakReady, stream.ready.length);
      peakBytes = Math.max(peakBytes, stream.bytes);
      count = stream.resident.size;
      for (const [entry, resident] of stream.resident) {
        if (seen.has(resident)) continue;
        seen.add(resident);
        firstFrames ??= times.length;
        promotions.push({ ms: now - start, count, id: entry.view.texture });
      }
    }
    raf = requestAnimationFrame(frame);
  }
  raf = requestAnimationFrame(frame);
  window.finishSample = () => {
    cancelAnimationFrame(raf);
    const stream = arena.sandbox.detail.stream;
    const missing = [...stream.wanted].filter(entry => !stream.resident.has(entry) ||
      entry.bindings.some(({ surface, slot }) => surface[slot].image !== stream.resident.get(entry).image));
    const sorted = times.toSorted((a, b) => a - b);
    return { firstMs: promotions[0]?.ms, lastMs: promotions.at(-1)?.ms, firstFrames, peakActive, peakReady, peakBytes,
      wanted: stream.wanted.size, missing: missing.length, images: count, frames: times.length,
      p95: sorted[Math.ceil(times.length * 0.95) - 1], max: sorted.at(-1),
      slowFrames: times.filter(t => t > 1000 / 60).length, promotions, times };
  };
}

try {
  page = await browser.newPage({ viewport: { width: 1280, height: 720 } });
  page.setDefaultTimeout(90000);
  const error = message => {
    const description = phase + ' ' + message;
    if (!report.errors.includes(description)) {
      console.error(description);
      report.errors.push(description);
    }
  };
  page.on('pageerror', e => error(e.message));
  page.on('console', msg => {
    if (/GPUValidationError|GPUDeviceLost|Unable to (stream map texture pack|load surface index)/.test(msg.text()))
      error(msg.text());
  });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Network.enable');
  await cdp.send('Network.setCacheDisabled', { cacheDisabled: true });
  recordRequests(cdp);
  const limit = (latency, mbps) => cdp.send('Network.emulateNetworkConditions', {
    offline: false, latency, downloadThroughput: mbps ? mbps * 1e6 / 8 : -1, uploadThroughput: -1,
  });
  await instrumentNuke(page, 'high');
  await page.goto('http://localhost:' + Number(port) + '/', { waitUntil: 'domcontentloaded' });
  await page.waitForFunction(() => window.arena?.ready && arena.sandbox.detail?.textures.length);
  await page.evaluate(() => arena.sandbox.pending);
  report.backend = await page.evaluate(() => arena.renderer.backend.isWebGPUBackend ? 'WebGPU' : 'WebGL2');
  async function wide() {
    await page.evaluate(() => {
      arena.setCameraPreset('overhead');
      arena.setFloorMode('all');
    });
    await page.waitForFunction(() => !arena.sandbox.detail.near && arena.rig.isOverhead);
  }
  async function approach() {
    await page.evaluate(() => arena.setFloorMode(0));
    await page.evaluate(approachB);
  }
  await wide();
  assert.equal(report.requests.length, 0, 'Wide shot started HD traffic');

  // Abort before the index arrives, then switch floors with multiple
  // cold transfers in flight and pull back before replacements finish.
  phase = 'cancel-index';
  await limit(1200, 2);
  await approach();
  await until(() => report.requests.length, 'index request');
  await wide();
  await until(() => report.requests[0].error, 'canceled index');
  assert.equal(report.requests[0].error, 'net::ERR_ABORTED');
  phase = 'lower';
  const packs = name => report.requests.filter(r => r.phase === name && r.pack);
  await approach();
  await until(() => packs('lower').length >= 2 && packs('lower').some(r => r.received > 0),
    'partial pack body before changing floors');
  phase = 'upper';
  await page.evaluate(() => arena.setFloorMode(1));
  await until(() => packs('upper').length, 'upper floor packs');
  await wide();
  await until(() => report.requests.every(r => r.duration !== undefined), 'canceled transfers');
  const canceled = [...packs('lower'), ...packs('upper')];
  assert.ok(canceled.every(r => r.error === 'net::ERR_ABORTED'), 'Unneeded transfer completed');
  assert.ok(canceled.some(r => r.received > 0), 'No response body interrupted');
  assert.deepEqual(await page.evaluate(() => {
    const s = arena.sandbox.detail.stream;
    return [s.active.size, s.ready.length, s.resident.size, s.failed.size];
  }), [0, 0, 0, 0]);
  assert.equal(await page.evaluate(async () => {
    for (const name of await caches.keys()) {
      const cache = await caches.open(name);
      if ((await cache.keys()).some(file => file.url.includes('/hd-'))) return true;
    }
    return false;
  }), false, 'Canceled pack entered Cache Storage');
  console.log('Canceled index and', canceled.length, 'packs on floor change and pullback');

  for (const [name, latency, mbps] of [
    ['local', 0, 0], ['mobile', 180, 12], ['slow', 600, 4], ['warm', 600, 4],
  ]) {
    phase = name;
    await limit(latency, mbps);
    // Low drops detail bindings and the index. Medium drops only HD mips.
    // Only the last run retains completed packs in isolated Cache Storage.
    await page.evaluate(async cold => {
      arena.setQuality(cold ? 'low' : 'medium');
      if (cold) {
        for (const key of await caches.keys()) {
          const cache = await caches.open(key);
          const files = (await cache.keys()).filter(req => /\/hd-[a-f0-9]+\.glbuf$/.test(new URL(req.url).pathname));
          await Promise.all(files.map(file => cache.delete(file)));
        }
        arena.setQuality('high');
        arena.setFloorMode(0);
      }
    }, name !== 'warm');
    // Give the previous quality/floor change its own frames. Measure the
    // camera move and streaming independently of rebuilding render targets.
    await page.waitForFunction(() => arena.sandbox.detail?.textures.length && !arena.sandbox.detail.request);
    await page.waitForTimeout(1000);
    await page.evaluate(startSample);
    if (name === 'warm') await page.evaluate(() => arena.setQuality('high'));
    else await page.evaluate(approachB);
    if (name === 'slow') {
      await page.waitForFunction(() => arena.sandbox.detail.stream?.active.size >= 2);
      assert.ok(await page.evaluate(() => arena.sandbox.model.visible &&
        arena.sandbox.detail.stream.resident.size === 0), 'Base map not visible during transfer');
      await page.screenshot({ path: join(out, 'waiting.png') });
    }
    await page.waitForFunction(() => {
      const s = arena.sandbox.detail.stream;
      return s?.settled && s.wanted.size && [...s.wanted].every(e => s.resident.has(e)) &&
        arena.rig.focusDistance / arena.sandbox.mapTransform.scale < 371;
    });
    const sample = await page.evaluate(() => finishSample());
    await until(() => packs(name).every(r => r.duration !== undefined), 'transfer events');
    // A texture can leave the frustum during the approach. Count aborted
    // requests separately from completed packs and their full payloads.
    const requests = packs(name).filter(r => r.error !== 'net::ERR_ABORTED');
    const canceled = packs(name).filter(r => r.error === 'net::ERR_ABORTED');
    const abortedBytes = canceled.reduce((sum, r) => sum + r.received, 0);
    const index = report.requests.find(r => r.phase === name && !r.pack);
    const bytes = requests.reduce((sum, r) => sum + r.received, 0);
    if (name === 'slow') {
      await page.waitForTimeout(350);
      sample.center = await page.evaluate(centerDetail, sample.promotions);
      console.log('Center', { half: sample.center.halfMs, clear: sample.center.clearMs });
      assert.ok(sample.center.initial > 0 && sample.center.clearMs, 'Central textures never converged');
    }
    const peakNetwork = Math.max(0, ...packs(name).map(r => packs(name)
      .filter(other => other.start <= r.start && other.start + other.duration > r.start).length));
    report.tests.push({ name, latency, mbps, packs: requests.length, aborted: canceled.length, abortedBytes,
      bytes, peakNetwork, indexBytes: index?.received ?? 0, ...sample });
    console.log(name, { packs: requests.length, bytes, images: sample.images, first: sample.firstMs,
      last: sample.lastMs, frames: sample.frames, p95: sample.p95, max: sample.max });
    assert.ok(sample.peakActive <= 5 && sample.peakBytes <= 96 * 1048576);
    assert.ok(sample.images && sample.firstFrames > 1 && sample.missing === 0);
    if (name === 'warm') {
      assert.equal(index, undefined, 'Quality change redownloaded the surface index');
      assert.equal(packs(name).length, 0, 'Warm stream redownloaded HD packs');
    } else {
      assert.ok(index?.ttfb >= latency * 0.9, 'Index latency not applied');
      assert.ok(bytes > 0 && requests.every(r => [200, 206].includes(r.status) && !r.error && r.ttfb >= latency * 0.9));
      for (const group of Map.groupBy(requests, r => r.file).values()) {
        let end = 0;
        const ranges = group.map(r => ({ start: r.status === 206 ? Number(r.range.match(/^bytes=(\d+)-/)[1]) : 0,
          length: r.received })).sort((a, b) => a.start - b.start);
        for (const range of ranges) {
          assert.ok(range.start >= end, 'Repeated HD bytes in ' + group[0].file);
          end = range.start + range.length;
        }
      }
      if (mbps) assert.ok(sample.lastMs >= bytes * 8 / (mbps * 1000) * 0.9, 'Bandwidth limit not applied');
    }
    if (name === 'slow') {
      await page.screenshot({ path: join(out, 'loaded.png') });
      continue; // Restore High from Medium without moving the camera.
    }
    phase = name + '-pullback';
    await wide();
  }
  assert.deepEqual(report.errors, []);
  report.passed = true;
} catch (error) {
  report.failure = String(error);
  await page?.screenshot({ path: join(out, 'failure.png'), timeout: 5000 }).catch(() => {});
  console.error('Failed during', phase, report.errors, report.requests.slice(-4));
  throw error;
} finally {
  await browser.close();
  await writeFile(join(out, 'streaming.json'), JSON.stringify(report, null, 2));
}
