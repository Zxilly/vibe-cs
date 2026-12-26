import type { ClipNames } from './LocalRig';
import type { RigEntry, RigFile } from './rigManifest';

export interface SavedRig {
  key: string;
  filename: string;
  names: ClipNames;
}

// Keep the list lightweight. Reading all saved weapons must never deserialize
// the GLBs. Mutations update both stores in the same transaction.
async function access<T>(
  mode: IDBTransactionMode,
  run: (bindings: IDBObjectStore, files: IDBObjectStore) => T,
): Promise<T> {
  const db = await new Promise<IDBDatabase>((resolve, reject) => {
    const request = indexedDB.open('watch3d-local-rigs', 1);
    let blocked = false;
    request.onblocked = () => {
      blocked = true;
      reject(new Error('Model storage blocked'));
    };
    request.onupgradeneeded = () => {
      request.result.createObjectStore('bindings', { keyPath: 'key' });
      request.result.createObjectStore('files');
    };
    request.onsuccess = () => blocked ? request.result.close() : resolve(request.result);
    request.onerror = () => reject(request.error);
  });
  try {
    return await new Promise<T>((resolve, reject) => {
      const tx = db.transaction(['bindings', 'files'], mode);
      tx.onabort = () => reject(tx.error);
      try {
        const requests = run(tx.objectStore('bindings'), tx.objectStore('files'));
        tx.oncomplete = () => resolve(requests);
      } catch (err) {
        tx.abort();
        reject(err);
      }
    });
  } finally {
    db.close();
  }
}

export async function listSavedRigs(): Promise<{ bindings: SavedRig[]; pack?: RigEntry[] }> {
  const { bindings, pack } = await access('readonly', (bindings, files) => ({
    bindings: bindings.getAll(), pack: files.get('pack'),
  }));
  return { bindings: bindings.result, pack: pack.result };
}

// Keep folder files separate from per-weapon overrides. A single transaction
// copies File handles directly, so a quota failure leaves the old pack intact.
export function replaceSavedPack(entries?: RigFile[]) {
  return access('readwrite', (_, files) => {
    files.delete(IDBKeyRange.bound('pack', 'pack/\uffff'));
    if (!entries) return;
    files.put(entries.map(({ key, filename, bytes }) => ({ key, filename, bytes })), 'pack');
    for (const { key, file } of entries) files.put(file, 'pack/' + key);
  });
}

export async function readPackFile(key: string): Promise<File> {
  const { pack, file } = await access('readonly', (_, files) => ({
    pack: files.get('pack'), file: files.get('pack/' + key),
  }));
  const entry = pack.result?.find((e: RigEntry) => e.key === key);
  if (!(file.result instanceof File) || file.result.name !== entry?.filename || file.result.size !== entry.bytes) {
    throw new Error('Missing local pack model');
  }
  return file.result;
}

export async function readSavedRig(key: string): Promise<SavedRig & { file: File }> {
  // A second tab can replace a model after this tab enumerates the index.
  // Always read the file and its exact take names from a single snapshot.
  const { info, file } = await access('readonly', (bindings, files) => ({
    info: bindings.get(key), file: files.get(key),
  }));
  if (!(file.result instanceof File) || info.result?.key !== key || typeof info.result.names?.idle !== 'string') {
    throw new Error('Missing local GLB or mapping');
  }
  return { ...info.result, filename: file.result.name, file: file.result };
}

export function saveRig(info: SavedRig, file: File) {
  return access('readwrite', (bindings, files) => {
    files.put(file, info.key);
    bindings.put(info);
  });
}

export function forgetRig(key: string) {
  return access('readwrite', (bindings, files) => {
    files.delete(key);
    bindings.delete(key);
  });
}
