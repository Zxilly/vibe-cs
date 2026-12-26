// Publish reusable content-addressed objects. No Demo inputs.
import { createHash } from 'node:crypto';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { gzipSync } from 'node:zlib';
import { parseCatalog } from '../src/renderer/viewmodel/equipment.ts';
import { parseRigManifest } from '../src/renderer/viewmodel/rigManifest.ts';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const hash = data => createHash('sha256').update(data).digest('hex');

async function pack(dir, bytes) {
  if (!bytes.length || bytes.length > 192 * 1024 * 1024) throw Error('Invalid draw buffer length');
  const id = hash(bytes);
  await writeFile(resolve(dir, id + '.glbuf'), gzipSync(bytes, { level: 4 }));
  return { id, size: bytes.length };
}

async function rigs(dir) {
  const folder = resolve(root, 'artifacts/watch3d-animations');
  const entries = parseRigManifest(JSON.parse(await readFile(resolve(folder, 'manifest.json'), 'utf8')));
  const index = {};
  for (const { key, filename, bytes } of entries) {
    const data = await readFile(resolve(folder, filename));
    if (data.length !== bytes || data.toString('ascii', 0, 4) !== 'glTF') throw Error('Invalid ' + filename);
    index[key] = await pack(dir, data);
  }
  return index;
}

const [type, output, ...extra] = process.argv.slice(2);
if (extra.length || !output || !['rigs', 'compositor'].includes(type)) {
  throw Error('Usage: pack-equipment.mjs rigs|compositor output-dir');
}
const dir = resolve(output, type);
await mkdir(dir, { recursive: true });
if (type === 'compositor') {
  const bytes = await readFile(resolve(root, 'target/wasm32-unknown-unknown/release/watch3d_compositor.wasm'));
  if (!WebAssembly.validate(bytes)) throw Error('Invalid compositor module');
  const { id, size } = await pack(dir, bytes);
  console.log('VITE_COMPOSITOR_REVISION=' + id);
  console.log('VITE_COMPOSITOR_SIZE=' + size);
} else {
  const index = await rigs(dir);
  parseCatalog(type, index);
  const data = JSON.stringify(Object.fromEntries(Object.keys(index).sort().map(key => [key, index[key]])));
  const path = resolve(dir, hash(data) + '.json');
  await writeFile(path, data);
  console.log(Object.keys(index).length, 'entries in', path);
}
