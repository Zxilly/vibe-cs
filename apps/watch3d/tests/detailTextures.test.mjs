import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { detailTextures } from '../src/renderer/detailTextures.ts';

const assets = new URL('../public/', import.meta.url);
const { maps } = JSON.parse(readFileSync(new URL('maps/manifest.json', assets)));

test('each exported map loads its directional atlas from the same buffer as the environment', () => {
  for (const { glbUrl, id } of maps) {
    const json = JSON.parse(readFileSync(new URL(glbUrl.slice(1), assets)));
    // UV transforms are baked into the geometry, so map samplers use raw UVs.
    assert.ok(!json.extensionsUsed?.includes('KHR_texture_transform'), id);
    const { directional, views } = detailTextures(json, json.materials);
    assert.equal(directional, json.scenes[0].extras.directional, id);
    const view = views.get(directional);
    assert.equal(json.buffers[view.buffer].uri, 'detail.glbuf', id);
    assert.ok(view.byteLength > 0, id);
    assert.equal(json.images[json.textures[directional].source].mimeType, 'image/png', id);
    assert.equal(views.get(directional), json.bufferViews[json.images[json.textures[directional].source].bufferView]);
  }
});

test('index zero and null distinguish an atlas from the neutral fallback', () => {
  const extras = { directional: 0, environment: { bufferView: 1 } };
  const json = {
    scenes: [{ extras }], textures: [{ source: 1 }], images: [{}, { bufferView: 2 }],
    bufferViews: [{}, { buffer: 4 }, { buffer: 4, byteOffset: 123, byteLength: 20 }],
  };
  assert.equal(detailTextures(json, []).views.get(0), json.bufferViews[2]);
  extras.directional = null;
  assert.equal(detailTextures(json, []).views.size, 0);
});
