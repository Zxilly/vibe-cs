import assert from 'node:assert/strict';
import test from 'node:test';
import { crc32 } from 'node:zlib';
import { selectVpkFiles, VpkSource } from '../src/renderer/viewmodel/vpkSource.ts';

// Mimic synchronous Blob reads, tracking the ranges actually touched by the worker.
globalThis.FileReaderSync = class {
  readAsArrayBuffer(slice) {
    return Uint8Array.from(slice).buffer;
  }
};

function file(name, data = Buffer.alloc(0), folder = 'csgo/') {
  const reads = [];
  return {
    name,
    webkitRelativePath: folder + name,
    size: data.length,
    reads,
    slice(start, end) {
      reads.push([start, end]);
      return data.subarray(start, end);
    },
  };
}

function entry(name, archive, offset, body, preload = '') {
  const header = Buffer.alloc(18);
  header.writeUInt32LE(crc32(preload + body));
  header.writeUInt16LE(preload.length, 4);
  header.writeUInt16LE(archive, 6);
  header.writeUInt32LE(offset, 8);
  header.writeUInt32LE(body.length, 12);
  header.writeUInt16LE(0xffff, 16);
  return Buffer.concat([Buffer.from(name + '\0'), header, Buffer.from(preload)]);
}

function directory(parts, inline = '') {
  const tree = Buffer.concat(parts.map((part) => Buffer.from(part)));
  const header = Buffer.alloc(28);
  header.writeUInt32LE(0x55aa1234);
  header.writeUInt32LE(2, 4);
  header.writeUInt32LE(tree.length, 8);
  header.writeUInt32LE(inline.length, 12);
  return Buffer.concat([header, tree, Buffer.from(inline)]);
}

const dir = 'pak01_dir.vpk';
const inline = 0x7fff;
const tree = directory([
  'TxT\0Scripts/Items\0',
  entry('items_game', 4, 2, 'tail', 'head'),
  entry('inline', inline, 1, 'data', 'pre'),
  entry('empty', inline, 0xffffffff, ''),
  entry('preload', 7, 0xffffffff, '', 'pre'),
  '\0\0',
  ' \0 \0', entry('README', 1000, 0, 'root'), '\0\0\0',
], '-data-');

test('selection sends only the csgo base archive from a game or installation folder', () => {
  for (const folder of ['CSGO/', 'Game/csgo/', 'Counter-Strike Global Offensive\\game\\CsGo\\', '']) {
    const wanted = [file('Pak01_DIR.VPK', undefined, folder), file('pak01_541.vpk', undefined, folder)];
    const files = [
      file('gameinfo.gi'), file('pak01_9999.vpk'), file('pak01_0000.vpk'),
      file(dir, undefined, 'game/core/'), file(dir, undefined, 'extras/csgo/'),
      file('pak01_textures_dir.vpk'), file('de_test.vpk'), ...wanted,
    ];
    assert.deepEqual(selectVpkFiles(files), wanted);
    assert.ok(files.every((f) => f.reads.length === 0));
  }
  assert.throws(() => selectVpkFiles([file('pak01_001.vpk')]), /Missing/);
  assert.throws(() => selectVpkFiles([file(dir), file(dir, undefined, 'game/csgo/')]), /Multiple/);
  assert.throws(() => new VpkSource([file(dir), file(dir)]), /Duplicate/);
});

test('VPK reads only requested slices, merges preloads and supports case-insensitive lookups', () => {
  const index = file(dir, tree);
  const part = file('PAK01_004.VPK', Buffer.from('--tail--'));
  const root = file('pak01_1000.vpk', Buffer.from('root'));
  const vpk = new VpkSource([part, root, index]);
  assert.equal(vpk.read('scripts/items/missing.txt'), undefined);
  assert.deepEqual(index.reads, [[0, 28], [28, tree.length - 6]]);
  assert.deepEqual(part.reads, []);
  assert.deepEqual(root.reads, []);
  assert.deepEqual(vpk.read('SCRIPTS\\Items\\items_game.txt'), Uint8Array.from(Buffer.from('headtail')));
  assert.deepEqual(part.reads, [[2, 6]]);
  assert.deepEqual(vpk.read('scripts/items/empty.txt'), new Uint8Array());
  vpk.read('scripts/items/preload.txt').fill(0);
  assert.equal(Buffer.from(vpk.read('scripts/items/preload.txt')).toString(), 'pre');
  assert.equal(Buffer.from(vpk.read('scripts/items/inline.txt')).toString(), 'predata');
  assert.deepEqual(index.reads[2], [tree.length - 5, tree.length - 1]);
  assert.equal(Buffer.from(vpk.read('readme')).toString(), 'root');
  assert.deepEqual(root.reads, [[0, 4]]);
});

test('missing, truncated and corrupt parts fail only when that resource is requested', () => {
  const path = 'scripts/items/items_game.txt';
  const source = (...parts) => new VpkSource([file(dir, tree), ...parts]);
  assert.throws(() => source().read(path), /Missing pak01_004/);
  const tiny = file('pak01_004.vpk', Buffer.from('tiny'));
  assert.throws(() => source(tiny).read(path), /range/);
  assert.deepEqual(tiny.reads, []);
  tiny.size = 10;
  assert.throws(() => source(tiny).read(path), /Short read/);
  assert.throws(() => source(file('pak01_004.vpk', Buffer.from('--oops'))).read(path), /checksum/);
});

test('invalid headers, sections, tree strings, entry bounds and duplicate virtual paths are rejected', () => {
  const parse = (data) => new VpkSource([file(dir, data)]);
  assert.throws(() => parse(tree.subarray(0, 27)), /range/);
  assert.throws(() => parse(Buffer.alloc(28)), /v2/);
  assert.throws(() => parse(tree.subarray(0, -1)), /section/);
  assert.throws(() => parse(directory(['txt'])), /string/);
  assert.throws(() => parse(directory(['\0padding'])), /Trailing/);
  const packed = (...entries) => directory(['txt\0 \0', ...entries, '\0\0\0']);
  const valid = entry('ok', 0, 0, 'x');
  assert.throws(() => parse(packed(entry('../out', 0, 0, 'x'))), /path/);
  assert.throws(() => parse(packed(entry('\ufeffhidden', 0, 0, 'x'))), /path/);
  assert.throws(() => parse(packed(entry('\u212A', 0, 0, 'x'))), /path/);
  assert.throws(() => parse(packed(valid, entry('OK', 1, 0, 'x'))), /Duplicate/);
  assert.throws(() => parse(packed(entry('x', inline, 0, 'x'))), /range/);
  assert.throws(() => parse(packed(entry('x', 4097, 0, 'x'))), /range/);
  assert.throws(() => parse(packed(valid.subarray(0, -1))), /entry/);
  assert.throws(() => parse(packed(entry('x', 0, 0, '', 'abcde').subarray(0, -5))), /range/);
});
