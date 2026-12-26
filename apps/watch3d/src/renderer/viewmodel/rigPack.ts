import { loadLocalRig, type LocalRig } from './LocalRig.ts';
import { parseRigManifest, type RigEntry } from './rigManifest.ts';
import { equipmentBuffer, equipmentCatalog, hostedEquipment, type PackedItem } from './equipment.ts';

const root = '/__watch3d-rigs/';
type DefaultRig = RigEntry & { packed?: PackedItem };
async function readIndex(): Promise<Map<string, DefaultRig>> {
  if (hostedEquipment) {
    const entries = await equipmentCatalog('rigs');
    return new Map([...entries].map(([key, packed]) =>
      [key, { key, filename: key + '.glb', bytes: packed.size, packed }]));
  }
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
  if (typeof location === 'undefined') return;
  return index ??= readIndex().catch(error => { index = undefined; throw error; });
}

export function fetchDefaultRig(key: string, signal: AbortSignal) {
  return defaultRigIndex()?.then(entries => readDefaultRig(entries.get(key), signal));
}

async function readDefaultRig(entry: DefaultRig | undefined, signal: AbortSignal): Promise<LocalRig | undefined> {
  if (!entry) return;
  signal.throwIfAborted();
  if (entry.packed) {
    const bytes = await equipmentBuffer('rigs', entry.packed, signal);
    return loadLocalRig(new File([bytes], entry.filename, { type: 'model/gltf-binary' }));
  }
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
