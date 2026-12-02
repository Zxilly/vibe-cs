import { type AssetContainer, type AssetTexture, check, finite, flag, list, numbers, object, openAssetContainer, within } from './assetContainer';

type Rect = readonly [number, number, number, number];

export interface FireSpriteSheet<E extends 'bc3' | 'bc6h'> {
  readonly texture: AssetTexture<E>;
  readonly sequences: readonly {
    readonly id: number;
    readonly clamp: boolean;
    readonly totalTime: number;
    readonly frames: readonly { readonly duration: number; readonly cropped: Rect; readonly uncropped: Rect }[];
  }[];
}

/** Source coordinates and directions from the authored snapshot, in particle order. */
export interface FireSnapshot {
  readonly count: number;
  readonly positions: Float32Array;
  readonly normals: Float32Array;
  readonly radii: Float32Array;
}

export interface FireFillerSnapshot extends FireSnapshot {
  readonly opacity: Float32Array;
  readonly scratch: Float32Array;
}

interface PackedNoise {
  readonly edge: number;
  readonly data: Uint8Array<ArrayBuffer>;
}

export interface UtilitySpriteAtlas extends FireSpriteSheet<'bc3'> {
  readonly incendiaryGas: FireSpriteSheet<'bc3'>;
  readonly smokeNoise: PackedNoise;
  readonly smokeDither: PackedNoise | null;
  readonly fireEdge: FireSnapshot;
  readonly fireFiller: FireFillerSnapshot;
  readonly heFlare: AssetTexture<'bc3'>;
  readonly molotovCenter: FireSpriteSheet<'bc3'>;
  readonly molotovOutline: FireSpriteSheet<'bc3'>;
  readonly incendiaryOutline: FireSpriteSheet<'bc6h'>;
}

function positive(value: unknown): number {
  const n = finite(value);
  check(n > 0);
  return n;
}

function readSheet<E extends 'bc3' | 'bc6h'>(
  container: AssetContainer, value: unknown, encoding: E, maxEdge: number,
): FireSpriteSheet<E> {
  const manifest = object(value);
  const texture = container.texture(manifest['texture'], [encoding]);
  const top = texture.mips[0]!;
  check(top.width <= maxEdge && top.height <= maxEdge && top.width % 4 === 0 && top.height % 4 === 0 && texture.mips.length <= 12);
  for (const [level, mip] of texture.mips.entries()) {
    check(mip.width === Math.max(1, top.width >> level) && mip.height === Math.max(1, top.height >> level));
  }

  const entries = list(manifest['sequences']);
  check(entries.length > 0 && entries.length <= 64);
  const ids = new Set<number>();
  let frameCount = 0;
  const sequences = entries.map((entry) => {
    const source = object(entry);
    const id = within(source['id'], 0, 0xffff_ffff);
    check(!ids.has(id));
    ids.add(id);
    const raw = list(source['frames']);
    frameCount += raw.length;
    check(raw.length > 0 && raw.length <= 1024 && frameCount <= 4096);
    const frames = raw.map((value) => {
      const frame = object(value);
      const cropped = numbers(frame['cropped'], 4) as [number, number, number, number];
      const uncropped = numbers(frame['uncropped'], 4) as [number, number, number, number];
      // An authored transparent frame retains its display time and has a single-point crop.
      check((cropped[0] < cropped[2] && cropped[1] < cropped[3]) || (cropped[0] === cropped[2] && cropped[1] === cropped[3]));
      check(uncropped[0] < uncropped[2] && uncropped[1] < uncropped[3]);
      check(cropped.every((n) => n >= 0 && n <= 1) && uncropped[0] <= cropped[0] && uncropped[1] <= cropped[1]
        && uncropped[2] >= cropped[2] && uncropped[3] >= cropped[3]);
      const duration = finite(frame['duration']);
      check(duration >= 0);
      return { cropped, uncropped, duration };
    });
    check(frames.some(({ duration }) => duration > 0));
    return { id, clamp: flag(source['clamp']), totalTime: positive(source['totalTime']), frames };
  });
  return { texture, sequences };
}

function readSnapshot(container: AssetContainer, value: unknown): FireSnapshot {
  const source = object(value);
  const size = within(source['count'], 1, 4096);
  const positions = container.float32s(source['positions'], size * 3);
  const normals = container.float32s(source['normals'], size * 3);
  const radii = container.float32s(source['radii'], size);
  check(positions.every(Number.isFinite) && normals.every(Number.isFinite) && radii.every((r) => Number.isFinite(r) && r >= 0));
  check(positions.byteOffset + positions.byteLength === normals.byteOffset && normals.byteOffset + normals.byteLength === radii.byteOffset);
  return { count: size, positions, normals, radii };
}

function readNoise(container: AssetContainer, buffer: ArrayBuffer, value: unknown, dimensions: 2 | 3): PackedNoise {
  const source = object(value);
  const edge = within(source['edge'], 1, dimensions === 2 ? 256 : 128);
  check((edge & (edge - 1)) === 0);
  const byteLength = dimensions === 2 ? edge ** 2 : 2 * edge ** 3;
  return { edge, data: new Uint8Array(buffer, container.at(source['offset'], byteLength), byteLength) };
}

export function readUtilitySprites(buffer: ArrayBuffer): UtilitySpriteAtlas {
  check(buffer.byteLength <= 16 * 1024 * 1024);
  const container = openAssetContainer(buffer, 'VSPR', 5);
  const { manifest } = container;
  const fire = readSheet(container, manifest, 'bc3', 2048);
  const heFlare = container.texture(manifest['heFlare'], ['bc3'] as const);
  const flareTop = heFlare.mips[0]!;
  check(heFlare.mips.length === 1 && flareTop.width === flareTop.height && flareTop.width <= 512 && flareTop.width % 4 === 0);
  const molotovOutline = readSheet(container, manifest['molotovOutline'], 'bc3', 2048);
  const incendiaryOutline = readSheet(container, manifest['incendiaryOutline'], 'bc6h', 1024);
  const molotovCenter = readSheet(container, manifest['molotovCenter'], 'bc3', 1024);
  const edge = object(manifest['fireEdge']);
  const filler = object(manifest['fireFiller']);
  check(edge['opacity'] === null && edge['scratch'] === null);
  const fireEdge = readSnapshot(container, edge);
  const core = readSnapshot(container, filler);
  const opacity = container.float32s(filler['opacity'], core.count);
  const scratch = container.float32s(filler['scratch'], core.count);
  check(opacity.every((alpha) => alpha >= 0 && alpha <= 1) && scratch.every(Number.isFinite));
  const smokeNoise = readNoise(container, buffer, manifest['smokeNoise'], 3);
  const smokeDither = manifest['smokeDither'] === null ? null : readNoise(container, buffer, manifest['smokeDither'], 2);
  const incendiaryGas = readSheet(container, manifest['incendiaryGas'], 'bc3', 2048);
  const gas = incendiaryGas.texture.mips;
  const lastGas = gas.at(-1)!.data;
  const lastMip = molotovCenter.texture.mips.at(-1)!.data;
  check(lastMip.byteOffset + lastMip.byteLength === fireEdge.positions.byteOffset
    && fireEdge.radii.byteOffset + fireEdge.radii.byteLength === core.positions.byteOffset
    && core.radii.byteOffset + core.radii.byteLength === opacity.byteOffset
    && opacity.byteOffset + opacity.byteLength === scratch.byteOffset
    && scratch.byteOffset + scratch.byteLength === smokeNoise.data.byteOffset
    && smokeNoise.data.byteOffset + smokeNoise.data.byteLength === gas[0]!.data.byteOffset
    && lastGas.byteOffset + lastGas.byteLength === (smokeDither?.data.byteOffset ?? buffer.byteLength)
    && (smokeDither === null || smokeDither.data.byteOffset + smokeDither.data.byteLength === buffer.byteLength));
  return { ...fire, incendiaryGas, smokeNoise, smokeDither, heFlare, molotovOutline, incendiaryOutline, molotovCenter, fireEdge, fireFiller: { ...core, opacity, scratch } };
}
