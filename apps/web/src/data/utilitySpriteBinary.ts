import { type AssetContainer, type AssetTexture, check, finite, flag, list, numbers, object, openAssetContainer, within } from './assetContainer';
import type { NativeUtilitySpriteBundle, NativeUtilitySprites } from './utilitySprites';

type Rect = readonly [number, number, number, number];

export interface FireSpriteSheet<E extends 'bc3' | 'bc6h' | 'rgba8'> {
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

export interface UtilitySpriteAtlas extends FireSpriteSheet<'bc3'>, NativeUtilitySpriteBundle {
  readonly incendiaryGas: FireSpriteSheet<'bc3'>;
  readonly ctIgnitionBurst: FireSpriteSheet<'bc3'>;
  readonly smokeNoise: PackedNoise;
  readonly smokeDither: PackedNoise | null;
  readonly fireEdge: FireSnapshot;
  readonly fireFiller: FireFillerSnapshot;
  readonly heLens: AssetTexture<'bc3' | 'rgba8'>;
  readonly heFireballSmoke: FireSpriteSheet<'bc3' | 'rgba8'>;
  readonly heFireballHeat: FireSpriteSheet<'bc3' | 'rgba8'>;
  readonly heFireballFlame: FireSpriteSheet<'bc3' | 'rgba8'>;
  readonly molotovCenter: FireSpriteSheet<'bc3'>;
  readonly molotovOutline: FireSpriteSheet<'bc3'>;
  readonly incendiaryOutline: FireSpriteSheet<'bc6h'>;
}

function positive(value: unknown): number {
  const n = finite(value);
  check(n > 0);
  return n;
}

function readSheet<E extends 'bc3' | 'bc6h' | 'rgba8'>(
  container: AssetContainer, value: unknown, encodings: readonly E[], maxEdge: number,
): FireSpriteSheet<E> {
  const manifest = object(value);
  const texture = container.texture(manifest['texture'], encodings);
  const top = texture.mips[0]!;
  check(top.width <= maxEdge && top.height <= maxEdge && texture.mips.length <= 12
    && (texture.encoding === 'rgba8' || (top.width % 4 === 0 && top.height % 4 === 0)));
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

// Order follows the payload layout, independently of JSON member order.
const NATIVE_TEXTURES = {
  scopeCircle: 'rgba8', scopeLens: 'rgba8', scopeLineBlur: 'rgba8', tracer: 'rgba8',
  molotovScorch: 'bc7', heScorch: 'bc7', bloodDecal: 'bc7', concreteDecal: 'bc7',
  woodDecal: 'bc7', metalDecal: 'bc7', c4Led: 'rgba8', c4Cookie: 'rgba8',
} as const satisfies { [K in keyof NativeUtilitySprites['textures']]: NativeUtilitySprites['textures'][K]['encoding'] };
const NATIVE_SHEETS = {
  muzzleFire: 2048, muzzleFlame: 1024, muzzleAlternate: 1024, muzzleSmoke: 1024,
  impactSpark: 256, impactDust: 1024, bloodSpray: 2048, headshot: 1024,
} as const satisfies Record<keyof NativeUtilitySprites['sheets'], number>;

function readNativeSprites(container: AssetContainer, value: unknown): NativeUtilitySprites {
  const native = object(value);
  const textures = object(native['textures']);
  const sheets = object(native['sheets']);
  check(Object.keys(textures).length === Object.keys(NATIVE_TEXTURES).length);
  check(Object.keys(sheets).length === Object.keys(NATIVE_SHEETS).length);
  const nativeTextures = Object.entries(NATIVE_TEXTURES).map(([key, encoding]) => {
    const texture = container.texture(textures[key], [encoding]);
    const { width, height } = texture.mips[0]!;
    check(texture.mips.length === 1 && width <= 1024 && height <= 1024
      && (encoding === 'rgba8' || (width % 4 === 0 && height % 4 === 0)));
    return [key, texture] as const;
  });
  const nativeSheets = Object.entries(NATIVE_SHEETS).map(([key, maxEdge]) => {
    const sheet = readSheet(container, sheets[key], ['bc3'], maxEdge);
    check(sheet.texture.mips.length === 1);
    return [key, sheet] as const;
  });
  return {
    textures: Object.fromEntries(nativeTextures) as NativeUtilitySprites['textures'],
    sheets: Object.fromEntries(nativeSheets) as NativeUtilitySprites['sheets'],
  };
}

export function readUtilitySprites(buffer: ArrayBuffer): UtilitySpriteAtlas {
  check(buffer.byteLength <= 32 * 1024 * 1024);
  const container = openAssetContainer(buffer, 'VSPR', 7);
  const { manifest } = container;
  const fire = readSheet(container, manifest, ['bc3'], 2048);
  const heFlare = container.texture(manifest['heFlare'], ['bc3'] as const);
  const flareTop = heFlare.mips[0]!;
  check(heFlare.mips.length === 1 && flareTop.width === flareTop.height && flareTop.width <= 512 && flareTop.width % 4 === 0);
  const molotovOutline = readSheet(container, manifest['molotovOutline'], ['bc3'], 2048);
  const incendiaryOutline = readSheet(container, manifest['incendiaryOutline'], ['bc6h'], 1024);
  const molotovCenter = readSheet(container, manifest['molotovCenter'], ['bc3'], 1024);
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
  const incendiaryGas = readSheet(container, manifest['incendiaryGas'], ['bc3'], 2048);
  const ctIgnitionBurst = readSheet(container, manifest['ctIgnitionBurst'], ['bc3'], 1024);
  const heLens = container.texture(manifest['heLens'], ['bc3', 'rgba8'] as const);
  const lensTop = heLens.mips[0]!;
  check(heLens.mips.length === 1 && lensTop.width <= 512 && lensTop.height <= 512
    && (heLens.encoding === 'rgba8' || (lensTop.width % 4 === 0 && lensTop.height % 4 === 0)));
  const heFireballSmoke = readSheet(container, manifest['heFireballSmoke'], ['bc3', 'rgba8'], 1024);
  const heFireballHeat = readSheet(container, manifest['heFireballHeat'], ['bc3', 'rgba8'], 512);
  const heFireballFlame = readSheet(container, manifest['heFireballFlame'], ['bc3', 'rgba8'], 512);

  const native = readNativeSprites(container, manifest['native']);
  const levels = (texture: AssetTexture) => texture.mips.map(({ data }) => data);
  let offset = container.at(0, 0);
  for (const view of [
    ...levels(fire.texture), ...levels(heFlare), ...levels(molotovOutline.texture),
    ...levels(incendiaryOutline.texture), ...levels(molotovCenter.texture),
    fireEdge.positions, fireEdge.normals, fireEdge.radii, core.positions, core.normals, core.radii, opacity, scratch,
    smokeNoise.data, ...levels(incendiaryGas.texture), ...levels(ctIgnitionBurst.texture),
    ...levels(heLens), ...levels(heFireballSmoke.texture), ...levels(heFireballHeat.texture), ...levels(heFireballFlame.texture),
    ...(smokeDither ? [smokeDither.data] : []),
    ...Object.values(native.textures).flatMap(levels),
    ...Object.values(native.sheets).flatMap((sheet) => levels(sheet.texture)),
  ]) {
    check(view.byteOffset === offset);
    offset += view.byteLength;
  }
  check(offset === buffer.byteLength);
  return {
    ...fire, native, incendiaryGas, ctIgnitionBurst, smokeNoise, smokeDither, heFlare, heLens, heFireballSmoke, heFireballHeat,
    heFireballFlame, molotovOutline, incendiaryOutline, molotovCenter, fireEdge, fireFiller: { ...core, opacity, scratch },
  };
}
