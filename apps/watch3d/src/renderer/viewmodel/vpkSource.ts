// FileReaderSync is worker-only. This module is also imported on the main thread
// to narrow a webkitdirectory selection before any File handles are cloned.
declare const FileReaderSync: new () => { readAsArrayBuffer(blob: Blob): ArrayBuffer };

const HEADER = 28;
const ENTRY = 18;
const INLINE = 0x7fff;
const MAX_ARCHIVE = 4_096;
const MAX_PATH = 1_024;
const MIB = 1024 * 1024;
const partName = /^pak01_(dir|\d{3}|[1-9]\d{3})\.vpk$/i;

/** Select just the base game archive. In particular, game/core also contains a pak01. */
export function selectVpkFiles(files: Iterable<File> | ArrayLike<File>): File[] {
  const selected: File[] = [];
  let folder: string | undefined;
  let hasDirectory = false;
  for (const file of Array.from(files)) {
    const part = partName.exec(file.name)?.[1].toLowerCase();
    if (!part || Number(part) > MAX_ARCHIVE) continue;
    const relative = file.webkitRelativePath.replaceAll('\\', '/').toLowerCase();
    const parent = relative.slice(0, relative.lastIndexOf('/') + 1);
    if (parent && parent !== 'csgo/' && !/(^|\/)game\/csgo\/$/.test(parent)) continue;
    if (folder !== undefined && folder !== parent) throw new Error('Multiple CS2 installations selected');
    folder = parent;
    if (part === 'dir') hasDirectory = true;
    selected.push(file);
  }
  if (!hasDirectory) throw new Error('Missing game/csgo/pak01_dir.vpk');
  return selected;
}

const crcTable = Uint32Array.from({ length: 256 }, (_, byte) => {
  for (let i = 0; i < 8; i++) byte = (byte >>> 1) ^ (byte & 1 ? 0xedb88320 : 0);
  return byte;
});

function crc32(data: Uint8Array): number {
  let crc = 0xffffffff;
  for (let i = 0; i < data.length; i++) crc = (crc >>> 8) ^ crcTable[(crc ^ data[i]) & 255];
  return (crc ^ 0xffffffff) >>> 0;
}

// Store only the offset of each entry. Its metadata and preload bytes remain
// in the directory tree, so indexing never reads the multi-GB archive parts.
function indexTree(tree: DataView, inlineSize: number): Map<string, number> {
  const entries = new Map<string, number>();
  const bytes = new Uint8Array(tree.buffer);
  const decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
  let cursor = 0;
  let pathBytes = 0;
  function name(): string {
    const start = cursor;
    const end = bytes.indexOf(0, start);
    if (end < 0 || end - start > MAX_PATH) throw new Error('Invalid VPK directory string');
    cursor = end + 1;
    const part = decoder.decode(bytes.subarray(start, end));
    if (/[^ -~]/.test(part)) throw new Error('Invalid VPK path');
    return part;
  }
  for (let extension = name(); extension; extension = name()) {
    if (/[/\\]/.test(extension)) throw new Error('Invalid VPK extension');
    const suffix = extension === ' ' ? '' : '.' + extension;
    for (let directory = name(); directory; directory = name()) {
      const prefix = directory === ' ' ? '' : directory + '/';
      for (let filename = name(); filename; filename = name()) {
        const path = (prefix + (filename === ' ' ? '' : filename) + suffix).toLowerCase();
        // A repeated directory prefix can expand far beyond the on-disk tree.
        pathBytes += path.length;
        if (pathBytes > 128 * MIB || path.length > MAX_PATH || /[/\\]/.test(filename) || /[:\\]/.test(path)
          || path.split('/').some((part) => !part || part === '.' || part === '..')) {
          throw new Error('Invalid VPK path');
        }
        if (entries.has(path)) throw new Error('Duplicate VPK entry');
        if (entries.size >= 1_000_000 || cursor + ENTRY > bytes.length || tree.getUint16(cursor + 16, true) !== 0xffff) {
          throw new Error('Invalid VPK entry');
        }
        const preload = tree.getUint16(cursor + 4, true);
        const archive = tree.getUint16(cursor + 6, true);
        const offset = tree.getUint32(cursor + 8, true);
        const length = tree.getUint32(cursor + 12, true);
        if (preload + length > 256 * MIB || cursor + ENTRY + preload > bytes.length
          || (archive === INLINE ? length > 0 && offset + length > inlineSize : archive > MAX_ARCHIVE)) {
          throw new Error('Invalid VPK entry range');
        }
        entries.set(path, cursor);
        cursor += ENTRY + preload;
      }
    }
  }
  if (cursor !== bytes.length) throw new Error('Trailing VPK directory data');
  return entries;
}

/** Synchronous, read-only VPK v2 input for the WASM decoder in a dedicated worker. */
export class VpkSource {
  private readonly reader = new FileReaderSync();
  private readonly archives = new Map<number, File>();
  private readonly tree: DataView;
  private readonly entries: Map<string, number>;

  constructor(files: readonly File[]) {
    for (const file of files) {
      const part = partName.exec(file.name)?.[1].toLowerCase();
      if (!part) continue;
      const index = part === 'dir' ? INLINE : Number(part);
      if (this.archives.has(index)) throw new Error('Duplicate VPK part');
      this.archives.set(index, file);
    }
    const dir = this.archives.get(INLINE);
    if (!dir) throw new Error('Missing pak01_dir.vpk');
    const header = new DataView(this.range(dir, 0, HEADER));
    if (header.getUint32(0, true) !== 0x55aa1234 || header.getUint32(4, true) !== 2) {
      throw new Error('Expected a VPK v2 archive');
    }
    const treeSize = header.getUint32(8, true);
    const inlineSize = header.getUint32(12, true);
    const declaredSize = HEADER + treeSize + inlineSize
      + header.getUint32(16, true) + header.getUint32(20, true) + header.getUint32(24, true);
    // Source 2 can append a certificate outside the declared sections.
    if (treeSize > 128 * MIB || declaredSize > dir.size || dir.size - declaredSize > 16 * MIB) {
      throw new Error('Invalid VPK section sizes');
    }
    this.tree = new DataView(this.range(dir, HEADER, treeSize));
    this.entries = indexTree(this.tree, inlineSize);
  }

  private range(file: File, offset: number, length: number): ArrayBuffer {
    if (offset + length > file.size) throw new Error('VPK range exceeds ' + file.name);
    const data = this.reader.readAsArrayBuffer(file.slice(offset, offset + length));
    if (data.byteLength !== length) throw new Error('Short read from ' + file.name);
    return data;
  }

  read(path: string): Uint8Array | undefined {
    const at = this.entries.get(path.replaceAll('\\', '/').toLowerCase());
    if (at === undefined) return undefined;
    const preload = this.tree.getUint16(at + 4, true);
    const archive = this.tree.getUint16(at + 6, true);
    const offset = this.tree.getUint32(at + 8, true);
    const length = this.tree.getUint32(at + 12, true);
    const start = archive === INLINE ? HEADER + this.tree.byteLength + offset : offset;
    const file = this.archives.get(archive);
    if (length && !file) throw new Error('Missing pak01_' + String(archive).padStart(3, '0') + '.vpk');
    // Empty and preload-only entries may carry an unused 0xffffffff offset.
    const body = length && file ? new Uint8Array(this.range(file, start, length)) : new Uint8Array();
    const data = preload ? new Uint8Array(preload + length) : body;
    if (preload) {
      data.set(new Uint8Array(this.tree.buffer, at + ENTRY, preload));
      data.set(body, preload);
    }
    if (crc32(data) !== this.tree.getUint32(at, true)) throw new Error('VPK checksum mismatch for ' + path);
    return data;
  }
}
