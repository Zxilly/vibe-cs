import { parseOnlineSource, type OnlineSource } from '../player/online.ts';

export interface Pairing {
  source: OnlineSource;
  offset: number;
}

// File names repeat across tournaments. Keep an explicit correction local to
// this file, and persist neither the file contents nor the original share URL.
function key(file: File) {
  return 'watch3d:video:' + file.size + ':' + file.name;
}

export function savedPair(file: File): Pairing | null {
  try {
    const value = JSON.parse(localStorage.getItem(key(file)) ?? 'null');
    if (typeof value?.url !== 'string' || !Number.isFinite(value.offset)) return null;
    const source = parseOnlineSource(value.url);
    return source && !source.live ? { source, offset: value.offset } : null;
  } catch {
    return null;
  }
}

export function savePair(file: File, pair: Pairing | null) {
  try {
    if (pair) localStorage.setItem(key(file), JSON.stringify({ url: pair.source.url, offset: pair.offset }));
    else localStorage.removeItem(key(file));
    return true;
  } catch {
    return false;
  }
}
