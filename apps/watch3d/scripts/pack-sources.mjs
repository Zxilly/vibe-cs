// Package a separately authored, redistributable source set. Only files named
// by sources.json are eligible. This tool never discovers a game or uploads data.
import { createHash } from 'node:crypto';
import { lstat, mkdir, readFile, writeFile } from 'node:fs/promises';
import { dirname, join, resolve } from 'node:path';
import { parseCatalog, validSourcePath } from '../src/renderer/viewmodel/equipment.ts';

const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const maxSize = 256 * 1024 * 1024;
const forbidden = /\.(?:vpk|dem)$/i;

async function folder(path, create, checked = new Set()) {
  if (checked.has(path)) return;
  const parent = dirname(path);
  if (parent !== path) await folder(parent, create, checked);
  const info = await lstat(path).catch(error => {
    if (!create || error.code !== 'ENOENT') throw error;
  });
  if (!info) await mkdir(path);
  else if (!info.isDirectory()) throw Error('Expected a directory without symlinks: ' + path);
  checked.add(path);
}

async function source(root, relative, checked) {
  if (typeof relative !== 'string' || /[:\\\x00-\x1f]/.test(relative)
    || relative.split('/').some(part => !part || /[. ]$/.test(part) || forbidden.test(part))) {
    throw Error('Expected a relative source file path');
  }
  const path = join(root, relative);
  if (/(^|\/)(?:steamapps\/common|game\/csgo|counter-strike global offensive)(\/|$)/i.test(path.replaceAll('\\', '/'))) {
    throw Error('Expected an independent source set outside game directories');
  }
  await folder(dirname(path), false, checked);
  const info = await lstat(path);
  if (!info.isFile() || info.nlink !== 1 || !info.size || info.size > maxSize) {
    throw Error('Expected a regular source file of 1 byte to 256 MiB: ' + relative);
  }
  return path;
}

async function publish(dir, data, extension) {
  const id = hash(data);
  const path = join(dir, id + extension);
  try {
    await writeFile(path, data, { flag: 'wx' });
  } catch (error) {
    if (error.code !== 'EEXIST') throw error;
    const info = await lstat(path);
    if (!info.isFile() || info.size !== data.length || hash(await readFile(path)) !== id) {
      throw Error('Conflicting source object: ' + path);
    }
  }
  return id;
}

export async function packSources(input, output) {
  const root = resolve(input);
  const checked = new Set();
  const manifest = JSON.parse(await readFile(await source(root, 'sources.json', checked), 'utf8'));
  if (!manifest || typeof manifest !== 'object' || Array.isArray(manifest)) throw Error('Invalid sources.json');
  const files = new Map();
  for (const [name, relative] of Object.entries(manifest)) {
    const key = name.toLowerCase();
    if (/[^ -~]/.test(name) || !validSourcePath(key) || forbidden.test(key) || files.has(key)) {
      throw Error('Invalid or duplicate source path: ' + name);
    }
    files.set(key, await source(root, relative, checked));
  }
  if (!files.has('scripts/items/items_game.txt')) throw Error('Missing item definitions');
  const dir = resolve(output, 'sources');
  await folder(dir, true);
  const entries = [];
  for (const key of [...files.keys()].sort()) {
    const data = await readFile(files.get(key));
    if (!data.length || data.length > maxSize || data.subarray(0, 4).toString('hex') === '3412aa55'
      || /^(PBDEMS2|HL2DEMO)$/.test(data.subarray(0, 7).toString('latin1'))) {
      throw Error('Invalid source object: ' + key);
    }
    const id = await publish(dir, data, '.glbuf');
    entries.push([key, { id, size: data.length }]);
  }
  parseCatalog('sources', Object.fromEntries(entries));
  // Serializing an object directly would move integer-like names ahead of other paths.
  const fields = entries.map(([key, item]) => JSON.stringify(key) + ':' + JSON.stringify(item));
  const index = Buffer.from('{' + fields.join(',') + '}');
  const revision = await publish(dir, index, '.json');
  return join(dir, revision + '.json');
}

if (import.meta.main) {
  const [input, output, ...extra] = process.argv.slice(2);
  if (!input || !output || extra.length) throw Error('Usage: node scripts/pack-sources.mjs <input-dir> <output-root>');
  console.log(await packSources(input, output));
}
