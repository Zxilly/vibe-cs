import assert from 'node:assert/strict';
import { setImmediate as flush } from 'node:timers/promises';
import test from 'node:test';
import { gzipSync } from 'node:zlib';
import { Matrix4, PerspectiveCamera, SRGBColorSpace, Texture, Vector4 } from 'three/webgpu';
import { SurfaceStream } from '../src/renderer/surfaceStream.ts';

const top = { minZ: 50, maxZ: Infinity };
const bottom = { minZ: -Infinity, maxZ: 50 };
const all = { minZ: -Infinity, maxZ: Infinity };
const tileBytes = Math.ceil(512 * 512 * 16 / 3);

async function fixture(t, { revision = 'aabbccdd', waitForRead, waitForDecode, padding = 0 } = {}) {
  const camera = new PerspectiveCamera(45, 1, 0.1, 10000);
  camera.position.z = 500;
  const index = {
    sceneRevision: revision,
    cells: [
      [0, 0, 100, 10, 900, 256, 0, 90, 110],
      [0, 0, 0, 10, 600, 256, 1, -10, 10],
      [120, 0, 100, 10, 2000, 256, 2, 90, 110], // outside the map cut
      [0, 0, 100, 10, 2000, 8, 3, 90, 110], // already minified
    ],
    textures: Array.from({ length: 4 }, (_, texture) => ({
      texture, width: 512, height: 512, uri: 'hd-01234567.glbuf',
      offset: padding + texture, length: 1, mimeType: 'image/webp',
    })),
  };
  t.mock.method(globalThis, 'fetch', async url => {
    assert.equal(url.href, 'https://example.org/maps/quality.glbuf');
    return new Response(gzipSync(JSON.stringify(index)));
  });
  const closed = [];
  globalThis.createImageBitmap = async blob => {
    const [id] = new Uint8Array(await blob.arrayBuffer());
    if (waitForDecode) await waitForDecode(id);
    return { width: 512, height: 512, id, close: () => closed.push(id) };
  };
  t.after(() => { delete globalThis.createImageBitmap; });
  const planes = index.textures.map(() => {
    const base = new Texture({ width: 256, height: 256 });
    base.colorSpace = SRGBColorSpace;
    return { map: base };
  });
  const bases = planes.map(p => p.map);
  const slots = new Map(planes.map((plane, material) => [plane, { material, base: material }]));
  const layered = { s2LayerMap: bases[0] };
  slots.set(layered, { material: 4, layer: 0 });
  const reads = [];
  const stream = new SurfaceStream(new URL('https://example.org/maps/detail.glbuf'), 'aabbccdd',
    slots, async (url, signal, { byteLength, range }) => {
      assert.equal(byteLength, padding + 4);
      reads.push({ url, signal, range });
      if (waitForRead) await waitForRead();
      const data = new Uint8Array(byteLength);
      data.set([0, 1, 2, 3], padding);
      return range ? data.buffer.slice(range.start, range.end) : data.buffer;
    });
  const transform = { mapMatrix: new Matrix4(), scale: 1 };
  const box = new Vector4(-80, -80, 80, 80);
  const frame = (now, range, budget = tileBytes) =>
    stream.update(now, camera, transform, 720, range, box, budget);
  frame(0, all);
  while (stream.loading) await flush();
  return { stream, planes, bases, layered, frame, reads, closed, camera };
}

test('adjacent visible images share one range with offsets relative to its start', async t => {
  const padding = 128 * 1024;
  const { frame, reads, planes, stream } = await fixture(t, { padding });
  frame(10, all, tileBytes * 2);
  await flush();
  frame(20, all, tileBytes * 2);
  frame(40, all, tileBytes * 2);
  assert.deepEqual(reads.map(r => r.range), [{ start: padding, end: padding + 2 }]);
  assert.deepEqual(planes.map(p => p.map.image.id), [0, 1, undefined, undefined]);
  stream.clearTextures();
});

test('changing floors abandons a range that cannot serve the new image in the same pack', async t => {
  const padding = 128 * 1024;
  const delay = Promise.withResolvers();
  const { frame, reads, planes, stream } = await fixture(t, { padding, waitForRead: () => delay.promise });
  frame(10, top);
  frame(20, bottom);
  assert.ok(reads[0].signal.aborted);
  delay.resolve();
  await flush();
  frame(30, bottom);
  await flush();
  frame(40, bottom);
  assert.deepEqual(reads.map(r => r.range.start), [padding, padding + 1]);
  assert.deepEqual(planes.map(p => p.map.image.id), [undefined, 1, undefined, undefined]);
  stream.clearTextures();
});

test('one pack can feed multiple visible slots without upgrading clipped or minified tiles', async t => {
  const { frame, planes, bases, layered, reads, closed, stream } = await fixture(t);
  frame(10, all, tileBytes * 4);
  await flush();
  assert.equal(frame(20, all, tileBytes * 4), true);
  assert.equal(frame(22, all, tileBytes * 4), false);
  assert.equal(frame(35, all, tileBytes * 4), true);
  assert.equal(reads.length, 1);
  assert.equal(reads[0].url, 'https://example.org/maps/hd-01234567.glbuf');
  assert.equal(planes[0].map, layered.s2LayerMap);
  assert.equal(layered.s2LayerMap.colorSpace, SRGBColorSpace);
  assert.deepEqual(planes.map(p => p.map.image.id), [0, 1, undefined, undefined]);
  stream.clearTextures();
  assert.deepEqual(planes.map(p => p.map), bases);
  assert.deepEqual(closed, [0, 1]);
});

test('changing floors under a one-image budget evicts the previous mip and restores all its slots', async t => {
  const { frame, planes, bases, layered, closed, stream } = await fixture(t);
  frame(10, top);
  await flush();
  assert.equal(frame(20, top), true);
  frame(30, bottom);
  await flush();
  assert.equal(frame(40, bottom), true);
  assert.equal(planes[0].map, bases[0]);
  assert.equal(layered.s2LayerMap, bases[0]);
  assert.equal(planes[1].map.image.id, 1);
  assert.deepEqual(closed, [0]);
  stream.clearTextures();
});

test('leaving a shot cancels an in-flight pack and closes decoded images awaiting upload', async t => {
  const { frame, reads, planes, bases, stream, closed } = await fixture(t);
  frame(10, top);
  stream.pause();
  await flush();
  assert.equal(reads[0].signal.aborted, true);
  frame(20, top);
  await flush();
  stream.clearTextures();
  assert.deepEqual(closed, [0]);
  assert.equal(planes[0].map, bases[0]);
});

for (const stage of ['read', 'decode']) {
  test(`changing floors during a delayed ${stage} reuses the pack for the newly visible mip`, async t => {
    const delay = Promise.withResolvers();
    const { frame, reads, planes, bases, layered, stream, closed } = await fixture(t, {
      waitForRead: stage === 'read' ? () => delay.promise : undefined,
      waitForDecode: stage === 'decode' ? () => delay.promise : undefined,
    });
    frame(10, top);
    await flush();
    frame(80, bottom);
    assert.equal(reads[0].signal.aborted, false);
    assert.deepEqual(planes.map(p => p.map), bases);
    delay.resolve();
    await flush();
    assert.equal(frame(400, bottom), true);
    assert.equal(reads.length, 1);
    assert.equal(planes[0].map, bases[0]);
    assert.equal(layered.s2LayerMap, bases[0]);
    assert.equal(planes[1].map.image.id, 1);
    assert.deepEqual(closed, stage === 'read' ? [] : [0]);
    stream.clearTextures();
  });
}

test('a late decode from a cancelled shot cannot satisfy or cancel a new request for the same pack', async t => {
  const first = Promise.withResolvers(), second = Promise.withResolvers();
  const pending = [first, second];
  const { frame, reads, planes, bases, stream, closed } = await fixture(t, {
    waitForDecode: () => pending.shift().promise,
  });
  frame(10, top);
  await flush();
  stream.pause();
  frame(30, top);
  await flush();
  assert.equal(reads[0].signal.aborted, true);
  first.resolve();
  await flush();
  assert.equal(frame(40, top), false);
  assert.deepEqual(closed, [0]);
  assert.equal(planes[0].map, bases[0]);
  assert.equal(reads.length, 2);
  second.resolve();
  await flush();
  assert.equal(frame(60, top), true);
  assert.equal(planes[0].map.image.id, 0);
  stream.clearTextures();
  assert.deepEqual(closed, [0, 0]);
});

test('a quality change frees GPU mips but preserves the validated index for the same base bindings', async t => {
  const { frame, planes, bases, stream, closed } = await fixture(t);
  frame(10, top);
  await flush();
  assert.equal(frame(20, top), true);
  stream.clearTextures();
  assert.equal(stream.bytes, 0);
  assert.equal(planes[0].map, bases[0]);
  assert.deepEqual(closed, [0]);
  frame(40, top);
  await flush();
  assert.equal(frame(60, top), true);
  assert.equal(planes[0].map.image.id, 0);
  assert.equal(fetch.mock.callCount(), 1);
  stream.clearTextures();
});

test('reducing a close-up budget immediately drops only the excess and reuses the central mip', async t => {
  const { frame, stream, planes, reads, closed } = await fixture(t);
  frame(10, all, tileBytes * 2);
  await flush();
  frame(20, all, tileBytes * 2);
  frame(40, all, tileBytes * 2);
  const central = planes[0].map;
  frame(50, all, tileBytes);
  assert.equal(stream.bytes, tileBytes);
  assert.equal(planes[0].map, central);
  assert.deepEqual(closed, [1]);
  assert.equal(reads.length, 1);
  frame(60, all, tileBytes * 2);
  await flush();
  frame(80, all, tileBytes * 2);
  assert.equal(planes[0].map, central);
  assert.equal(stream.bytes, tileBytes * 2);
  stream.clearTextures();
});

test('a floor change discards decoded obsolete mips before the next upload', async t => {
  const { frame, stream, closed, planes } = await fixture(t);
  frame(10, all, tileBytes * 2);
  await flush();
  assert.equal(stream.ready.length, 2);
  assert.equal(frame(20, bottom), true);
  assert.deepEqual(closed, [0]);
  assert.equal(planes[1].map.image.id, 1);
  stream.clearTextures();
});

test('a stale spatial index cannot replace textures in a newer scene', async t => {
  const warning = t.mock.method(console, 'warn', () => {});
  const { frame, reads, stream } = await fixture(t, { revision: 'bbbbbbbb' });
  frame(10, top);
  assert.equal(reads.length, 0);
  assert.match(warning.mock.calls[0].arguments[1].message, /Mismatched/);
  stream.clearTextures();
});
