import assert from 'node:assert/strict';
import test from 'node:test';
import { indexRigFolder, parseRigManifest } from '../src/renderer/viewmodel/rigManifest.ts';
import { skinnedGlb } from './fixtures/skinnedGlb.mjs';

const model = skinnedGlb();
const manifest = {
  format: 'watch3d-local-rig-glb-2.0', weaponCount: 2, totalBytes: model.size * 2,
  weapons: {
    ak47: { file: 'ak47.glb', bytes: model.size },
    knife_t: { file: 'knife_t.glb', bytes: model.size },
  },
};

function member(path, blob) {
  const file = new File([blob], path.split('/').at(-1));
  Object.defineProperty(file, 'webkitRelativePath', { value: 'models/' + path });
  if (file.name !== 'manifest.json') {
    file.text = file.slice = file.arrayBuffer = file.stream = () => assert.fail('GLBs must load on demand');
  }
  return file;
}

test('the root manifest indexes files without decoding any models', async () => {
  const index = member('manifest.json', JSON.stringify(manifest));
  const ak = member('ak47.glb', model);
  const knife = member('knife_t.glb', model);
  const files = [index, knife, member('nested/ak47.glb', ''), ak];
  const entries = await indexRigFolder(files);
  assert.deepEqual(entries, [
    { key: 'ak47', filename: 'ak47.glb', bytes: model.size, file: ak },
    { key: 'knife_t', filename: 'knife_t.glb', bytes: model.size, file: knife },
  ]);
  await assert.rejects(indexRigFolder(files.slice(1)));
  await assert.rejects(indexRigFolder(files.slice(0, -1)));
  await assert.rejects(indexRigFolder([index, knife, member('ak47.glb', '')]));
  await assert.rejects(indexRigFolder([...files, ak]));
});

test('a bad entry, count, or size rejects the entire pack', () => {
  for (const bad of [null, {}, [], { ...manifest, format: 'other' }, { ...manifest, weapons: {} },
    { ...manifest, weaponCount: 3 }, { ...manifest, totalBytes: -1 }]) {
    assert.throws(() => parseRigManifest(bad));
  }
  for (const [key, file, bytes = model.size] of [
    ['other', 'other.glb'], ['ak47', '../ak47.glb'], ['ak47', 'knife_t.glb'],
    ['ak47', 'ak47.glb', 0], ['ak47', 'ak47.glb', 64.5], ['ak47', 'ak47.glb', 129 * 1024 * 1024],
  ]) {
    assert.throws(() => parseRigManifest({
      ...manifest, totalBytes: bytes + model.size,
      weapons: { knife_t: manifest.weapons.knife_t, [key]: { file, bytes } },
    }));
  }
});
