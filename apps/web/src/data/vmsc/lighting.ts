/** The sun, the lights shaded at run time, the lightmap atlas of a scene, and the light streams of its batches. */
import { check, list, numbers, object, optional, pair, triple, within, type BufferViews, type Pair, type Raw, type Triple } from './fields';
import type { MapTextureEncoding, TextureRefs } from './textures';

/** Most lights a scene draws (map_scene/lighting.rs MAX_LIGHTS). */
export const MAX_LIGHTS = 256;

type Row = readonly [number, number, number, number];

/**
 * A light the game shades at run time, as VRF's lighting_barn.slang shades it; Source space, `p` the point
 * `(x, y, z, 1)` lit (docs/map-scene/lighting.md).
 */
export interface MapLight {
  /** Clip rows, `clip[i] = dot(frustum[i], p)`: lit where `clip / clip.w` is within (-1, 1) in x and y, (0, 1) in z. */
  readonly frustum: readonly [Row, Row, Row, Row];
  /** Rows into the light's box, lit where each `dot(bounds[i], p)` is within one; all zero for none. */
  readonly bounds: readonly [Row, Row, Row];
  /** Low and high corners of a box holding all it lights. */
  readonly reach: readonly [Triple, Triple];
  /** `w` zero: xyz is the unit direction toward it. Otherwise where it shines from, falling off as `w / max(d², w)`. */
  readonly position: Row;
  /** Linear, brightness applied. */
  readonly color: Triple;
  /** `smoothstep(0, 1, x + y * distance)`. */
  readonly distanceFade: Pair;
  /** Fade rates over the frustum depth from its near and far planes; zero is none. */
  readonly skirt: Pair;
  /** `saturate(x + y * dot(forward, toward the light))`, toward the nearest point of `±segment` around `position`. */
  readonly angleFade: Pair;
  readonly forward: Triple;
  readonly segment: Triple;
  /** The frustum's soft edge: inner extents in x and y, and the roundness, zero for a rectangle. */
  readonly edge: Triple;
  /** The channel of the baked shadows that holds this light's; null when it has none. */
  readonly channel: number | null;
}

export interface MapLighting {
  /** Source space, unit length, toward the sun. */
  readonly sunDirection: Triple;
  /** Linear; zero is no sun. */
  readonly sunColor: Triple;
  /** Null when no batch is lightmapped: every lit batch is lit by its probe light alone. */
  readonly lightmap: {
    readonly irradiance: number;
    /**
     * BC4, BC5 or BC7: the baked shadows of up to four lights, channel by channel, one where shadowed. A BC4 holds the
     * sun's alone, a single block of zeros when it has none.
     */
    readonly shadow: number;
    /** The channel of `shadow` holding the sun's shadows; null when the sun has none. */
    readonly sunChannel: number | null;
    readonly uvScale: Pair;
  } | null;
  /** Shaded at run time on every lit batch of the map, not its 3D skybox. */
  readonly lights: readonly MapLight[];
}

const SHADOW_CHANNELS: Partial<Record<MapTextureEncoding, number>> = { bc4: 1, bc5: 2, bc7: 4 };

function decodeLight(value: unknown): MapLight {
  const source = object(value);
  const row = (entry: unknown) => numbers(entry, 4) as Row;
  const rows = (entry: unknown, length: number) => {
    const values = list(entry);
    check(values.length === length);
    return values.map(row);
  };
  const reach = list(source['reach']);
  check(reach.length === 2);
  const position = row(source['position']);
  const color = triple(source['color']);
  check(position[3] >= 0 && color.every((channel) => channel >= 0));
  return {
    frustum: rows(source['frustum'], 4) as unknown as MapLight['frustum'],
    bounds: rows(source['bounds'], 3) as unknown as MapLight['bounds'],
    reach: [triple(reach[0]), triple(reach[1])],
    position,
    color,
    distanceFade: pair(source['distanceFade']),
    skirt: pair(source['skirt']),
    angleFade: pair(source['angleFade']),
    forward: triple(source['forward']),
    segment: triple(source['segment']),
    edge: triple(source['edge']),
    channel: optional(source['channel'], (channel) => within(channel, 0, 3)),
  };
}

export function decodeLighting(value: unknown, refs: TextureRefs, encodings: (index: number) => MapTextureEncoding): MapLighting {
  const source = object(value);
  const lights = list(source['lights']).map(decodeLight);
  check(lights.length <= MAX_LIGHTS);
  return {
    sunDirection: triple(source['sunDirection']),
    sunColor: triple(source['sunColor']),
    lightmap: optional(source['lightmap'], (entry) => {
      const lightmap = object(entry);
      const shadow = refs.lightmap(lightmap['shadow'], (encoding) => SHADOW_CHANNELS[encoding] !== undefined);
      return {
        irradiance: refs.lightmap(lightmap['irradiance'], (encoding) => encoding === 'bc6h'),
        shadow,
        sunChannel: optional(lightmap['sunChannel'], (channel) => within(channel, 0, SHADOW_CHANNELS[encodings(shadow)]! - 1)),
        uvScale: pair(lightmap['uvScale']),
      };
    }),
    lights,
  };
}

export interface MapBatchLight {
  /** Unsigned normalised lightmap coordinates; only a lit batch has them, and only in a lightmapped scene. */
  readonly lightmapUvs: Uint16Array | null;
  /**
   * The light probes' irradiance as (rgb / 255)^2 * 4 and the visible share of the sun; every lit batch has it.
   * Beside lightmap coordinates its irradiance lights what the baker left unlit in the lightmap, and the share of
   * the sun is unused; that irradiance is the probe volumes' alone, zero outside every volume.
   */
  readonly light: Uint8Array | null;
  /**
   * The baked shadows of the four light channels, one where shadowed; null reads as zero. Only on a lit batch without
   * lightmap coordinates.
   */
  readonly shadows: Uint8Array | null;
  /**
   * The probes' irradiance off the side the normal points away from, stored as `light`'s, and zero. Only on a batch of
   * a material lit from behind (litFromBehind) with `light` and without lightmap coordinates. Where present, the back
   * faces a two-sided material reverses the normal of take it in place of `light`'s irradiance, and `light`'s comes
   * through a transmissive one from behind; null, the back faces take `light`'s and nothing comes through from the
   * probes.
   */
  readonly backLight: Uint8Array | null;
}

/**
 * `lit`: the batch's material takes light; `litFromBehind`: and may take the probes' light off its back.
 * `lightmapped`: the scene has a lightmap that this batch may use.
 */
export function decodeBatchLight(
  source: Raw, views: BufferViews, vertices: number, { lit, litFromBehind }: { lit: boolean; litFromBehind: boolean },
  lightmapped: boolean,
): MapBatchLight {
  const stream = (offset: unknown) => optional(offset, (from) => views.bytes(from, vertices * 4));
  const light = stream(source['light']);
  const lightmapUvs = optional(source['lightmapUvs'], (from) => views.shorts(from, vertices * 2));
  const shadows = stream(source['shadows']);
  const backLight = stream(source['backLight']);
  check((light !== null) === lit && (lightmapUvs === null || (lit && lightmapped)));
  check(shadows === null || (lit && lightmapUvs === null));
  check(backLight === null || (litFromBehind && light !== null && lightmapUvs === null));
  return { lightmapUvs, light, shadows, backLight };
}
