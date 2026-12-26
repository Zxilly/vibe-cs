import { EXPORTED_WEAPONS } from '../itemKey.ts';

export type RigEntry = { key: string; filename: string; bytes: number };
export type RigFile = RigEntry & { file: File };

export function parseRigManifest(input: unknown): RigEntry[] {
  const manifest = input as {
    format: string; weapons: Record<string, { file: string; bytes: number }>;
    weaponCount: number; totalBytes: number;
  };
  if (manifest?.format !== 'watch3d-local-rig-glb-2.0' || !manifest.weapons
    || typeof manifest.weapons !== 'object' || Array.isArray(manifest.weapons)) {
    throw new Error('Invalid model pack format');
  }
  const entries = Object.entries(manifest.weapons).map(([key, item]) => {
    if (!EXPORTED_WEAPONS.has(key) || item?.file !== key + '.glb'
      || !Number.isSafeInteger(item.bytes) || item.bytes < 28 || item.bytes > 128 * 1024 * 1024) {
      throw new Error('Invalid weapon or model file');
    }
    return { key, filename: item.file, bytes: item.bytes };
  });
  if (!entries.length || entries.length !== manifest.weaponCount
    || entries.reduce((sum, item) => sum + item.bytes, 0) !== manifest.totalBytes) {
    throw new Error('Incomplete model pack');
  }
  return entries;
}

// Directory selection supplies file handles. Read only the root manifest now,
// leaving the GLB payloads on disk until their weapons enter the POV.
export async function indexRigFolder(files: File[]): Promise<RigFile[]> {
  const root = new Map<string, File>();
  for (const file of files) {
    if (file.webkitRelativePath.split('/').length !== 2) continue;
    if (root.has(file.name)) throw new Error('Duplicate model file');
    root.set(file.name, file);
  }
  const manifest = root.get('manifest.json');
  if (!manifest || manifest.size > 2 * 1024 * 1024) throw new Error('Invalid manifest file');
  return parseRigManifest(JSON.parse(await manifest.text())).map(entry => {
    const file = root.get(entry.filename);
    if (!file || file.size !== entry.bytes) throw new Error('Missing or truncated model file');
    return { ...entry, file };
  });
}
