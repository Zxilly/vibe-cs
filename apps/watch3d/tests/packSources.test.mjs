import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdir, mkdtemp, readFile, readdir, realpath, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { packSources } from '../scripts/pack-sources.mjs';
import { parseCatalog } from '../src/renderer/viewmodel/equipment.ts';

const items = 'scripts/items/items_game.txt';
const hash = bytes => createHash('sha256').update(bytes).digest('hex');

async function fixture(t) {
  const dir = await mkdtemp(join(await realpath(tmpdir()), 'watch3d-sources-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const input = join(dir, 'input');
  const output = join(dir, 'out');
  await mkdir(join(input, 'data'), { recursive: true });
  await writeFile(join(input, 'data', 'items.txt'), 'schema');
  await writeFile(join(input, 'data', 'pixel'), Buffer.of(42));
  const manifest = value => writeFile(join(input, 'sources.json'), JSON.stringify(value));
  return { input, output, manifest };
}

test('CLI publishes only allowlisted raw files with reproducible, deduplicated hashes', async t => {
  const { input, output, manifest } = await fixture(t);
  const values = { 'Z.vtex_c': 'data/pixel', [items.toUpperCase()]: 'data/items.txt', 'A.vtex_c': 'data/pixel' };
  await manifest(values);
  await writeFile(join(input, 'not-in-catalog.dem'), 'ignore');
  const script = fileURLToPath(new URL('../scripts/pack-sources.mjs', import.meta.url));
  const path = execFileSync(process.execPath, [script, input, output], { encoding: 'utf8', windowsHide: true }).trim();
  const index = await readFile(path);
  const dir = join(output, 'sources');
  assert.equal(path, join(dir, hash(index) + '.json'));
  const entries = parseCatalog('sources', JSON.parse(index));
  assert.deepEqual([...entries.keys()], ['a.vtex_c', items, 'z.vtex_c']);
  for (const [key, { id, size }] of entries) {
    const bytes = key === items ? Buffer.from('schema') : Buffer.of(42);
    assert.equal(id, hash(bytes));
    assert.equal(size, bytes.length);
    assert.deepEqual(await readFile(join(dir, id + '.glbuf')), bytes);
  }
  await manifest(Object.fromEntries(Object.entries(values).reverse()));
  assert.equal(await packSources(input, output), path);
  assert.equal((await readdir(dir)).length, 3);
  await writeFile(join(dir, entries.get(items).id + '.glbuf'), 'broken');
  await assert.rejects(packSources(input, output), /Conflicting/);
});

test('missing item definitions, duplicate and unsafe virtual paths fail before output', async t => {
  const { input, output, manifest } = await fixture(t);
  await manifest({ 'only.txt': 'data/items.txt' });
  await assert.rejects(packSources(input, output), /Missing item/);
  for (const key of ['../bad', '/bad', 'a//b', './path', '', 'x:y', 'x\\y', items.toUpperCase(),
    'x'.repeat(1025), '中文', 'a.VPK', 'b.DEM']) {
    await manifest({ [items]: 'data/items.txt', [key]: 'data/pixel' });
    await assert.rejects(packSources(input, output), /source path/);
  }
  await assert.rejects(readdir(output), { code: 'ENOENT' });
});

test('input is confined to a standalone source tree and may not include demos or packages', async t => {
  const { input, output, manifest } = await fixture(t);
  for (const value of ['../no', '/tmp/file', 'D:/path', 'x\\y', 'demo.DEM', 'archive.vpk', 'file.vpk.', null]) {
    await manifest({ [items]: value });
    await assert.rejects(packSources(input, output), /relative source/);
  }
  await manifest({ [items]: 'game/csgo/foo' });
  await assert.rejects(packSources(input, output), /game directories/);
  await manifest({ [items]: 'data/test' });
  for (const bytes of [Buffer.from('PBDEMS2\0'), Buffer.from('HL2DEMO\0'), Buffer.from('3412aa55', 'hex')]) {
    await writeFile(join(input, 'data', 'test'), bytes);
    await assert.rejects(packSources(input, output), /Invalid source object/);
  }
  await writeFile(join(input, 'data', 'test'), '');
  await assert.rejects(packSources(input, output), /regular source/);
});

test('symlinked folders cannot redirect input reads or output writes', async t => {
  const { input, output, manifest } = await fixture(t);
  const target = join(input, 'data');
  await symlink(target, join(input, 'link'), 'junction');
  await manifest({ [items]: 'link/items.txt' });
  await assert.rejects(packSources(input, output), /symlink/);
  await manifest({ [items]: 'data/items.txt' });
  await mkdir(output);
  await symlink(target, join(output, 'sources'), 'junction');
  await assert.rejects(packSources(input, output), /symlink/);
  assert.deepEqual((await readdir(target)).sort(), ['items.txt', 'pixel']);
});
