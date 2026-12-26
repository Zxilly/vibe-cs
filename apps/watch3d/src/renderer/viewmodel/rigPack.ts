import { loadLocalRig, type LocalRig } from './LocalRig.ts';
import { parseRigManifest, type RigEntry } from './rigManifest.ts';

const root = '/__watch3d-rigs/';
async function readIndex(): Promise<Map<string, RigEntry>> {
  const response = await fetch(root + 'manifest.json', { credentials: 'omit' });
  if (response.status === 404 || !response.headers.get('content-type')?.includes('application/json')) return new Map();
  if (!response.ok) throw new Error(`Local rig index HTTP ${response.status}`);
  const entries = parseRigManifest(await response.json());
  return new Map(entries.map(entry => [entry.key, entry]));
}

// One index per page. Cancelling a weapon switch must not cancel another
// weapon's index request. Only the selected weapon's binary is read.
let index: ReturnType<typeof readIndex> | undefined;
export function defaultRigIndex() {
  if (typeof location === 'undefined' || !['localhost', '127.0.0.1', '[::1]'].includes(location.hostname)) return;
  return index ??= readIndex();
}

export function fetchDefaultRig(key: string, signal: AbortSignal) {
  return defaultRigIndex()?.then(entries => readDefaultRig(entries.get(key), signal));
}

async function readDefaultRig(entry: RigEntry | undefined, signal: AbortSignal): Promise<LocalRig | undefined> {
  if (!entry) return;
  signal.throwIfAborted();
  const response = await fetch(root + entry.filename, { credentials: 'omit', signal });
  if (!response.ok || Number(response.headers.get('content-length')) !== entry.bytes) {
    throw new Error(`Local rig missing or changed: ${entry.filename}`);
  }
  const blob = await response.blob();
  signal.throwIfAborted();
  if (blob.size !== entry.bytes) throw new Error(`Incomplete rig: ${entry.filename}`);
  // Once parsing starts the selection owns disposal, even on a late switch.
  return loadLocalRig(new File([blob], entry.filename, { type: blob.type }));
}
