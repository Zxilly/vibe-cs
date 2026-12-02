import { type AssetTexture, check, finite, flag, list, numbers, object, openAssetContainer, within } from './assetContainer';

type Rect = readonly [number, number, number, number];

export interface UtilitySpriteAtlas {
  readonly texture: AssetTexture<'bc3'>;
  readonly heFlare: AssetTexture<'bc3'>;
  readonly sequences: readonly {
    readonly id: number;
    readonly clamp: boolean;
    readonly totalTime: number;
    readonly frames: readonly { readonly duration: number; readonly cropped: Rect; readonly uncropped: Rect }[];
  }[];
}

function positive(value: unknown): number {
  const n = finite(value);
  check(n > 0);
  return n;
}

function rect(value: unknown): Rect {
  const r = numbers(value, 4) as [number, number, number, number];
  check(r[0] < r[2] && r[1] < r[3]);
  return r;
}

export function readUtilitySprites(buffer: ArrayBuffer): UtilitySpriteAtlas {
  check(buffer.byteLength <= 8 * 1024 * 1024);
  const container = openAssetContainer(buffer, 'VSPR', 1);
  const { manifest } = container;
  const texture = container.texture(manifest['texture'], ['bc3'] as const);
  const heFlare = container.texture(manifest['heFlare'], ['bc3'] as const);
  const flareTop = heFlare.mips[0]!;
  check(heFlare.mips.length === 1 && flareTop.width === flareTop.height && flareTop.width <= 512 && flareTop.width % 4 === 0);
  const top = texture.mips[0]!;
  check(top.width <= 2048 && top.height <= 2048 && top.width % 4 === 0 && top.height % 4 === 0 && texture.mips.length <= 12);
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
      const cropped = rect(frame['cropped']);
      const uncropped = rect(frame['uncropped']);
      check(cropped.every((n) => n >= 0 && n <= 1) && uncropped[0] <= cropped[0] && uncropped[1] <= cropped[1]
        && uncropped[2] >= cropped[2] && uncropped[3] >= cropped[3]);
      return { cropped, uncropped, duration: positive(frame['duration']) };
    });
    return { id, clamp: flag(source['clamp']), totalTime: positive(source['totalTime']), frames };
  });
  return { texture, heFlare, sequences };
}
