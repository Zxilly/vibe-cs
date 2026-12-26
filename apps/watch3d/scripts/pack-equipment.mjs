// Build an immutable, compressed set of draw buffers. Only the two generated
// catalogues and their .glbuf objects are public. Demo files stay on disk.
import { createHash } from 'node:crypto';
import { spawn } from 'node:child_process';
import { openAsBlob } from 'node:fs';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { gzipSync } from 'node:zlib';
import { createFrameReader } from '../src/cstv/decodeFrames.ts';
import { demoSource } from '../src/cstv/demoSource.ts';
import { parseCatalog } from '../src/renderer/viewmodel/equipment.ts';
import { parseRigManifest } from '../src/renderer/viewmodel/rigManifest.ts';
import { gloveLook, weaponLook } from '../src/renderer/viewmodel/lookKey.ts';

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

function render(body) {
  const exe = resolve(root, 'target/release/examples/watch3d_appearance' + (process.platform === 'win32' ? '.exe' : ''));
  return new Promise((done, fail) => {
    const child = spawn(exe, [process.env.WATCH3D_CS2_DIR], { windowsHide: true, stdio: ['pipe', 'pipe', 'inherit'] });
    const chunks = [];
    child.on('error', fail);
    child.stdout.on('data', chunk => chunks.push(chunk));
    child.stdin.on('error', fail);
    child.on('close', code => code ? fail(Error('Cannot render ' + body)) : done(Buffer.concat(chunks)));
    child.stdin.end(body);
  });
}

async function looks(dir, demos) {
  const index = {};
  if (demos[0] === '--extend') {
    const file = demos[1];
    const prior = await readFile(file);
    if (resolve(file) !== resolve(dir, hash(prior) + '.json')) throw Error('Wrong base catalog');
    for (const [id, entry] of parseCatalog('looks', JSON.parse(prior))) index[id] = entry;
    demos = demos.slice(2);
  }
  if (!process.env.WATCH3D_CS2_DIR || !demos.length) throw Error('Set WATCH3D_CS2_DIR and supply .dem files');
  const requests = new Set();
  for (const file of demos) {
    const reader = createFrameReader(frame => {
      for (const player of frame.players) {
        const weapon = weaponLook(player), gloves = gloveLook(player);
        if (weapon) requests.add(weapon);
        if (gloves) requests.add(gloves);
      }
    });
    const result = await reader.parseDemo(demoSource(await openAsBlob(file)));
    if (result.status !== 'complete') throw Error('Failed to scan ' + file);
    console.log(file, requests.size, 'distinct appearances so far');
  }
  for (const body of requests) {
    const key = hash(body);
    if (!index[key]) index[key] = await pack(dir, await render(body));
  }
  return index;
}

const [type, output, ...demos] = process.argv.slice(2);
if (!output || !['rigs', 'looks'].includes(type)) throw Error('Usage: pack-equipment.mjs rigs|looks output-dir [demo...]');
const dir = resolve(output, type);
await mkdir(dir, { recursive: true });
const index = type === 'rigs' ? await rigs(dir) : await looks(dir, demos);
parseCatalog(type, index);
const data = JSON.stringify(Object.fromEntries(Object.keys(index).sort().map(key => [key, index[key]])));
const path = resolve(dir, hash(data) + '.json');
await writeFile(path, data);
console.log(Object.keys(index).length, 'entries in', path);
