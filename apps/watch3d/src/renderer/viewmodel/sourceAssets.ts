import CryptoJS from 'crypto-js';
import type { PackedItem } from './equipment.ts';

export interface AssetSource {
  read(path: string): Uint8Array | undefined;
}

// Rust resolves dependencies as it parses each material. Only the dedicated
// compositor worker may block here. Never put a file path or a Demo in a URL.
function fetchSource(url: string, item: PackedItem) {
  const xhr = new XMLHttpRequest();
  xhr.open('GET', url, false);
  xhr.responseType = 'arraybuffer';
  xhr.send();
  if (xhr.status !== 200) throw Error('Equipment source HTTP ' + xhr.status);
  const bytes = new Uint8Array(xhr.response);
  if (bytes.length !== item.size) throw Error('Wrong equipment source size');
  // Avoid constructing a word array the size of a large texture.
  const hash = CryptoJS.algo.SHA256.create();
  for (let i = 0; i < bytes.length; i += 65536) {
    hash.update(CryptoJS.lib.WordArray.create(bytes.subarray(i, i + 65536)));
  }
  if (hash.finalize().toString() !== item.id) throw Error('Wrong equipment source digest');
  return bytes;
}

const maxBytes = 64 * 1024 * 1024;

export class HostedSource implements AssetSource {
  private readonly data = new Map<string, Uint8Array>();
  private bytes = 0;
  private readonly base: string;
  private readonly index: ReadonlyMap<string, PackedItem>;

  constructor(base: string, index: ReadonlyMap<string, PackedItem>) {
    this.base = base;
    this.index = index;
  }

  read(path: string) {
    const item = this.index.get(path.toLowerCase());
    if (!item) return;
    const { id, size } = item;
    const cached = this.data.get(id);
    if (cached) {
      this.data.delete(id);
      this.data.set(id, cached);
      return cached;
    }
    const bytes = fetchSource(this.base + '/sources/' + id + '.glbuf', item);
    if (size <= maxBytes) {
      for (const [key, data] of this.data) {
        if (this.bytes + size <= maxBytes) break;
        this.bytes -= data.length;
        this.data.delete(key);
      }
      this.data.set(id, bytes);
      this.bytes += size;
    }
    return bytes;
  }
}
