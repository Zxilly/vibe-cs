import assert from 'node:assert/strict';
import { readdirSync, readFileSync, statSync } from 'node:fs';
import test from 'node:test';
import { crc32, gunzipSync } from 'node:zlib';

const assets = new URL('../public/', import.meta.url);
const { maps } = JSON.parse(readFileSync(new URL('maps/manifest.json', assets)));

// CRCs of the RGBA blobs in the master VPOSTs, independent of the Web export.
// Refresh these from the corresponding source map when replacing its grading.
const grading = {
  de_ancient: 0x4c27026c,
  de_anubis: 0x182981d6,
  de_cache: 0x93321dea,
  de_dust2: 0xa6f17a46,
  de_inferno: 0xb1a13e45,
  de_mirage: 0x23ec6fdd,
  de_nuke: 0xa63abe87,
};

test('all seven maps include the native 32³ display LUT for their master volume', () => {
  assert.deepEqual(maps.map(map => map.id).sort(), Object.keys(grading).sort());
  for (const { id, glbUrl, lighting } of maps) {
    const { size, uri } = lighting.colorLut;
    const lut = readFileSync(new URL(uri, new URL(glbUrl.slice(1), assets)));
    assert.equal(size, 32, id);
    assert.equal(lut.length, size ** 3 * 4, id);
    assert.equal(crc32(lut), grading[id], id);
  }
});

// Check an embedded image of each codec per map. Reading its containing pack
// also verifies the content-addressed filename without scanning all high mips.
function checkImage(scene, { uri, offset, length, mimeType, width, height }) {
  const pack = readFileSync(new URL(uri, scene));
  assert.equal(uri, `hd-${crc32(pack).toString(16).padStart(8, '0')}.glbuf`);
  const image = pack.subarray(offset, offset + length);
  if (mimeType === 'image/png') {
    assert.equal(image.toString('hex', 0, 8), '89504e470d0a1a0a');
    assert.equal(image.readUInt32BE(16), width);
    assert.equal(image.readUInt32BE(20), height);
  } else {
    assert.equal(image.toString('ascii', 0, 4), 'RIFF');
    assert.equal(image.readUInt32LE(4) + 8, length);
    assert.equal(image.toString('ascii', 8, 12), 'WEBP');
  }
}

for (const { id, glbUrl, sceneRevision } of maps) {
  test(`${id} HD index resolves surface materials and covers every pack without gaps`, () => {
    const scene = new URL(glbUrl.slice(1), assets);
    const data = readFileSync(scene);
    const gltf = JSON.parse(data);
    const index = JSON.parse(gunzipSync(readFileSync(new URL('quality.json.gz', scene))));
    assert.equal(sceneRevision, crc32(data).toString(16).padStart(8, '0'));
    assert.equal(index.sceneRevision, sceneRevision);
    const { cells, textures } = index;
    const slots = gltf.materials.map(m => [
      m.pbrMetallicRoughness.baseColorTexture?.index, m.extras.layer, m.extras.third,
      m.normalTexture?.index, m.occlusionTexture?.index,
    ].filter(index => index != null));
    const surfaces = new Set(slots.flat());
    const materials = new Set(gltf.meshes.flatMap(mesh => mesh.primitives.map(p => p.material)));
    assert.ok(cells.length > 0);
    for (const cell of cells) {
      const [, , z, radius, area, tile, material, minZ, maxZ] = cell;
      assert.ok(cell.length === 9 && cell.every(Number.isSafeInteger));
      assert.ok(materials.has(material) && slots[material]?.length, `missing surface ${material}`);
      assert.ok(radius > 0 && area > 0 && tile > 0);
      assert.ok(z - radius <= minZ && minZ <= z && z <= maxZ && maxZ <= z + radius);
    }

    assert.equal(new Set(textures.map(t => t.texture)).size, textures.length);
    const packs = Map.groupBy(textures, t => t.uri);
    const files = readdirSync(new URL('.', scene)).filter(f => f.startsWith('hd-') && f.endsWith('.glbuf'));
    assert.deepEqual([...packs.keys()].sort(), files.sort());
    for (const [uri, views] of packs) {
      assert.match(uri, /^hd-[0-9a-f]{8}\.glbuf$/);
      let end = 0;
      for (const { texture, width, height, offset, length, mimeType } of views) {
        assert.ok(surfaces.has(texture), `unreferenced texture ${texture}`);
        const base = gltf.textures[texture];
        const source = base.extensions?.EXT_texture_webp?.source ?? base.source;
        assert.ok(gltf.bufferViews[gltf.images[source].bufferView], `missing base image ${texture}`);
        assert.ok([width, height, length].every(n => Number.isSafeInteger(n) && n > 0));
        assert.ok(Math.max(width, height) > 128 && Math.max(width, height) <= 1024);
        assert.ok(mimeType === 'image/webp' || mimeType === 'image/png');
        assert.equal(offset, end, uri);
        end += length;
      }
      assert.equal(end, statSync(new URL(uri, scene)).size, uri);
    }
    for (const mime of ['image/webp', 'image/png']) {
      const sample = textures.find(t => t.offset > 0 && t.mimeType === mime) ?? textures.find(t => t.mimeType === mime);
      assert.ok(sample, `missing ${mime}`);
      checkImage(scene, sample);
    }
  });
}
