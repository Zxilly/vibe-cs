import type { SandboxPlayer, Vec3, Vec3Tuple } from '../types/sandbox';
import { loadMapTable } from './surfaceProfiles.ts';

export interface ActorProbes {
  sample(point: Vec3): { rgb: Vec3Tuple; sun: number } | undefined;
}

// Project the eye onto the viewmodel's near plane in Source space. This
// stays above low cover and moves with the observer when crouching.
export function sampleWeaponProbe(probes: ActorProbes | undefined,
  viewer: Pick<SandboxPlayer, 'position' | 'eyeHeight' | 'pitch' | 'yaw'>) {
  if (!probes) return;
  const yaw = viewer.yaw * Math.PI / 180, pitch = viewer.pitch * Math.PI / 180;
  const forward = 16 * Math.cos(pitch);
  return probes.sample({
    x: viewer.position.x + forward * Math.cos(yaw),
    y: viewer.position.y + forward * Math.sin(yaw),
    z: viewer.position.z + (viewer.eyeHeight ?? 64) - 16 * Math.sin(pitch),
  });
}

export async function decodeProbes(buffer: ArrayBuffer, revision: string): Promise<ActorProbes> {
  const stream = new Blob([buffer]).stream().pipeThrough(new DecompressionStream('gzip'));
  const bytes = new Uint8Array(await new Response(stream).arrayBuffer());
  const end = bytes.indexOf(10);
  if (end < 1 || end > 512) throw Error('Invalid probe header');
  const header = JSON.parse(new TextDecoder().decode(bytes.subarray(0, end)));
  const { origin, dimensions, step } = header;
  const cells = bytes.subarray(end + 1);
  // NativeActorLightingGrid is bounded to 128 samples per axis and
  // 262,144 cells. Reject partial downloads and stale map revisions.
  if (header.revision !== revision || !Array.isArray(origin) || origin.length !== 3 ||
      !origin.every(Number.isFinite) || !Number.isFinite(step) || step <= 0 ||
      !Array.isArray(dimensions) || dimensions.length !== 3 ||
      !dimensions.every(n => Number.isInteger(n) && n > 0 && n <= 128) ||
      cells.length > 4 * 262144 || cells.length !== 4 * dimensions[0] * dimensions[1] * dimensions[2]) {
    throw Error('Invalid actor lighting grid');
  }
  const [w, h, d] = dimensions;
  const [ox, oy, oz] = origin;
  return {
    sample(point) {
      const x = (point.x - ox) / step, y = (point.y - oy) / step, z = (point.z - oz) / step;
      if (!(x >= 0 && x <= w - 1 && y >= 0 && y <= h - 1 && z >= 0 && z <= d - 1)) return;
      const i = Math.floor(x), j = Math.floor(y), k = Math.floor(z);
      const u = x - i, v = y - j, t = z - k;
      let red = 0, green = 0, blue = 0, sun = 0;
      // Match the native 3D sampler. X varies fastest and trilinear filtering
      // happens in the encoded domain before expanding the HDR range.
      for (let corner = 0; corner < 8; corner++) {
        const weight = (corner & 1 ? u : 1 - u) * (corner & 2 ? v : 1 - v) * (corner & 4 ? t : 1 - t);
        if (!weight) continue;
        const offset = 4 * (i + (corner & 1) + w * (j + (corner >> 1 & 1) + h * (k + (corner >> 2))));
        red += cells[offset] * weight;
        green += cells[offset + 1] * weight;
        blue += cells[offset + 2] * weight;
        sun += cells[offset + 3] * weight;
      }
      return { rgb: [(red / 255) ** 2 * 4, (green / 255) ** 2 * 4, (blue / 255) ** 2 * 4], sun: sun / 255 };
    },
  };
}

export function loadProbes(gltfUrl: string, revision: string, signal: AbortSignal) {
  const url = new URL(`probes-${revision}.glbuf`, gltfUrl).href;
  return loadMapTable(url, revision, signal, decodeProbes);
}
