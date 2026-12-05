/** The 3D skybox, the cubes of the sky, fog and reflections, and the 2D sky. */
import { check, count, finite, grid, list, member, object, optional, triple, within, type BufferViews, type Triple } from './fields';
import { decodeGradientFog, type MapGradientFog } from './fog';
import type { MapBatch } from './geometry';
import { mipBytes } from './textures';

const MAX_CUBE_EDGE = 512;

/** The 3D skybox, drawn behind the map with a scaled camera. */
export interface MapSky {
  /** Where the map places it, in map space. */
  readonly reference: Triple;
  readonly camera: { readonly origin: Triple; readonly scale: number };
  readonly sunDirection: Triple;
  readonly sunColor: Triple;
  /** Its own gradient fog, else the map's; in map units. */
  readonly gradient: MapGradientFog | null;
  /** The grid of these batches, in sky space. */
  readonly origin: Triple;
  readonly step: Triple;
  readonly batches: readonly MapBatch[];
}

/** A cube of unsigned BC6H levels, or of BC1 ones in sRGB. */
export interface MapCube {
  readonly encoding: 'bc6h' | 'bc1';
  /** Face edge of the texture's largest level, which may not be shipped. */
  readonly sourceSize: number;
  /** Face edge of the first level. */
  readonly size: number;
  /** Level i has the edge size >> i and holds +X -X +Y -Y +Z -Z. */
  readonly mips: readonly Uint8Array[];
}

/** The 2D sky. */
export interface MapBackdrop {
  /** Index into the scene's cubes. */
  readonly cube: number;
  readonly intensity: Triple;
  /** Degrees. */
  readonly yaw: number;
}

/** `batch` decodes a batch of the skybox, which no lightmap covers. */
export function decodeSky(value: unknown, batch: (value: unknown) => MapBatch): MapSky {
  const source = object(value);
  const camera = object(source['camera']);
  const scale = finite(camera['scale']);
  check(scale > 0);
  return {
    reference: triple(source['reference']),
    camera: { origin: triple(camera['origin']), scale },
    sunDirection: triple(source['sunDirection']),
    sunColor: triple(source['sunColor']),
    gradient: optional(source['gradient'], decodeGradientFog),
    ...grid(source['position']),
    batches: list(source['batches']).map(batch),
  };
}

export function decodeCube(value: unknown, views: BufferViews): MapCube {
  const source = object(value);
  const encoding = member(['bc6h', 'bc1'] as const, source['encoding']);
  const size = within(source['size'], 1, MAX_CUBE_EDGE);
  const sourceSize = count(source['sourceSize']);
  check(sourceSize >= size);
  const mips = list(source['mips']).map((entry, level) => {
    const mip = object(entry);
    const edge = Math.floor(size / 2 ** level);
    const length = count(mip['length']);
    check(edge > 0 && length === 6 * mipBytes(encoding, edge, edge));
    return views.bytes(mip['offset'], length);
  });
  check(mips.length > 0);
  return { encoding, sourceSize, size, mips };
}

export function decodeBackdrop(value: unknown, cubes: number): MapBackdrop {
  const source = object(value);
  const cube = count(source['cube']);
  check(cube < cubes);
  return { cube, intensity: triple(source['intensity']), yaw: finite(source['yaw']) };
}
