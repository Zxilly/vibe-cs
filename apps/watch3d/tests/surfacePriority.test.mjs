import assert from 'node:assert/strict';
import { setImmediate as flush } from 'node:timers/promises';
import test from 'node:test';
import { gzipSync } from 'node:zlib';
import { Matrix4, PerspectiveCamera, Texture, Vector4 } from 'three/webgpu';
import { SurfaceStream } from '../src/renderer/surfaceStream.ts';

async function shot(t, tiles, budget = tiles.length) {
  const camera = new PerspectiveCamera(45, 1, 0.1, 10000);
  camera.position.z = 500;
  const transform = { mapMatrix: new Matrix4(), scale: 1 };
  const clip = new Vector4(-500, -500, 500, 500);
  const range = { minZ: -Infinity, maxZ: Infinity };
  const index = {
    sceneRevision: 'aabbccdd',
    cells: tiles.map(({ x = 0, area = 900 }, i) => [x, 0, 0, 24, area, 256, i, -10, 10]),
    textures: tiles.map(({ kb = 64 }, texture) => ({
      texture, width: 512, height: 512, uri: `hd-${texture}.glbuf`,
      offset: 0, length: kb * 1024, mimeType: 'image/webp',
    })),
  };
  t.mock.method(globalThis, 'fetch', async url => {
    assert.equal(url.pathname, '/maps/quality.json.gz');
    return new Response(gzipSync(JSON.stringify(index)));
  });
  const slots = new Map(tiles.map(({ slot = 'map' }, material) => {
    const texture = new Texture({ width: 256, height: 256 });
    const binding = slot === 'map' ? { base: material }
      : slot === 'normalMap' ? { normalTexture: { index: material } }
      : { occlusionTexture: { index: material } };
    return [{ [slot]: texture }, { material, ...binding }];
  }));
  const reads = [];
  const stream = new SurfaceStream(new URL('https://example.org/maps/detail.glbuf'), index.sceneRevision,
    slots, async (url, signal) => {
      const view = index.textures.find(v => url.endsWith(v.uri));
      reads.push({ id: view.texture, signal });
      const bytes = new Uint8Array(view.length);
      bytes[0] = view.texture;
      return bytes.buffer;
    });
  globalThis.createImageBitmap = async blob => ({
    width: 512, height: 512, id: (await blob.slice(0, 1).bytes())[0], close() {},
  });
  t.after(() => {
    stream.clearTextures();
    delete globalThis.createImageBitmap;
  });
  const tileBytes = Math.ceil(512 * 512 * 16 / 3);
  const frame = now => stream.update(now, camera, transform, 720, range, clip, budget * tileBytes);
  const order = () => [...stream.wanted].map(e => e.view.texture);
  const images = () => [...slots.keys()].map((surface, i) => surface[tiles[i].slot ?? 'map'].image.id);
  frame(0);
  while (stream.loading) await flush();
  return { camera, frame, reads, order, images };
}

test('the first request favors central color over larger edge patches and cheap shading maps', async t => {
  const { frame, reads, images } = await shot(t, [
    { x: 165, area: 3600, kb: 8 }, { slot: 'normalMap', kb: 4 }, { slot: 'aoMap', kb: 1 }, { kb: 128 },
  ]);
  frame(1);
  assert.equal(reads[0].id, 3);
  for (let now = 20; now <= 120; now += 20) {
    await flush();
    frame(now);
  }
  assert.deepEqual(images(), [0, 1, 2, 3]);
  assert.equal(reads.length, 4);
});

test('delivery favors fewer encoded bytes for equal detail without letting tiny slivers monopolize requests', async t => {
  const { frame, reads } = await shot(t, [{ kb: 320 }, { kb: 1, area: 180 }, { kb: 48 }]);
  frame(1);
  assert.equal(reads[0].id, 2);
});

test('a subpixel wobble keeps the queue stable and a pan reprioritizes without restarting wanted requests', async t => {
  const { frame, camera, order, reads } = await shot(t, [{ x: -75 }, { x: 75 }]);
  camera.position.x = -0.05;
  frame(1);
  assert.deepEqual(order(), [0, 1]);
  camera.position.x = 0.05;
  frame(200);
  assert.deepEqual(order(), [0, 1]);
  camera.position.x = 70;
  frame(400);
  assert.deepEqual(order(), [1, 0]);
  assert.equal(reads.length, 2);
  assert.ok(reads.every(r => !r.signal.aborted));
});

test('encoded size does not displace a resident mip under a one-image GPU budget', async t => {
  const { frame, camera, images, reads } = await shot(t, [{ x: -65, kb: 320 }, { x: 65, kb: 8 }], 1);
  camera.position.x = -3;
  frame(1);
  await flush();
  frame(20);
  assert.deepEqual(images(), [0, undefined]);
  camera.position.x = 4;
  frame(200);
  assert.equal(reads.length, 1);
  camera.position.x = 130;
  frame(400);
  await flush();
  frame(420);
  assert.deepEqual(images(), [undefined, 1]);
});
