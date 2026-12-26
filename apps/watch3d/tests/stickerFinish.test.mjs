import assert from 'node:assert/strict';
import test from 'node:test';
import { DataTexture, LinearFilter, MeshStandardNodeMaterial, NoColorSpace, SRGBColorSpace } from 'three/webgpu';
import { finishMaterial } from '../src/renderer/viewmodel/stickerFinish.ts';

const holo = { mask: 0, color: 0, kind: 'holo', crop: [4, 6, 16, 16],
  boost: 1.2, levels: [.1, 1, .7], factor: 63, clamp: true };
const glitter = { mask: 1, color: 1, kind: 'glitter', crop: [2, 4, 16, 16],
  boost: 1, levels: [.1, 1, .9], normal: 2, scale: 2.5, fit: true };

function build(layers) {
  const finish = {
    data: { size: [24, 8], tiles: [[0, 0, 8, 8], [8, 0, 8, 8], [16, 0, 8, 8]] },
    colors: { size: [16, 8], tiles: [[0, 0, 8, 8], [8, 0, 8, 8]] },
    layers,
  };
  const pending = [finish.data.size, finish.colors.size];
  const mat = finishMaterial({ finish }, size => {
    assert.deepEqual(size, pending.shift());
    return new DataTexture(new Uint8Array(size[0] * size[1] * 4), ...size);
  }, new MeshStandardNodeMaterial());
  assert.equal(pending.length, 0);
  return mat;
}

test('ordinary paint and paper stickers consume only the base PBR textures', () => {
  const mat = new MeshStandardNodeMaterial();
  assert.equal(finishMaterial({ finish: null }, assert.fail, mat), mat);
  assert.equal(mat.colorNode, null);
  assert.equal(mat.emissiveNode, null);
});

test('holographic stickers contribute to albedo and glitter adds glints after lighting', () => {
  const foil = build([holo]);
  assert.ok(foil.colorNode);
  assert.equal(foil.emissiveNode, null);
  const sparks = build([glitter]);
  assert.equal(sparks.colorNode, null);
  assert.ok(sparks.emissiveNode);
});

test('all five slots share two disposable atlases without filtering across tile boundaries', () => {
  const mat = build([holo, holo, glitter, holo, glitter]);
  const maps = Object.values(mat).filter(value => value?.isTexture);
  assert.deepEqual(maps, [mat.stickerData, mat.stickerColors]);
  assert.equal(mat.stickerData.colorSpace, NoColorSpace);
  assert.equal(mat.stickerColors.colorSpace, SRGBColorSpace);
  for (const map of maps) {
    assert.equal(map.generateMipmaps, false);
    assert.equal(map.minFilter, LinearFilter);
    assert.equal(map.magFilter, LinearFilter);
  }
  assert.ok(mat.colorNode && mat.emissiveNode);
});
