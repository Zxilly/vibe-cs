import { levelBytes, type AssetTexture, type TextureEncoding } from './assetContainer';
import type { NativeUtilitySpriteBundle } from './utilitySprites';

export function nativeSpriteFixture(): NativeUtilitySpriteBundle {
  const texture = <E extends TextureEncoding>(encoding: E): AssetTexture<E> => ({
    encoding, mips: [{ width: 4, height: 4, data: new Uint8Array(levelBytes(encoding, 4, 4)) }],
  });
  const sheet = () => ({
    texture: texture('bc3'),
    sequences: [{ id: 0, clamp: true, totalTime: 3, frames: [
      { duration: 1, cropped: [0, 0, 0.25, 0.5] as const, uncropped: [0, 0, 0.5, 0.5] as const },
      { duration: 2, cropped: [0.5, 0, 1, 0.5] as const, uncropped: [0.5, 0, 1, 0.5] as const },
    ] }],
  });
  return {
    heFlare: texture('bc3'),
    native: {
      textures: {
        scopeCircle: texture('rgba8'), scopeLens: texture('rgba8'), scopeLineBlur: texture('rgba8'),
        c4Cookie: texture('rgba8'), c4Led: texture('rgba8'), tracer: texture('rgba8'),
        molotovScorch: texture('bc7'), heScorch: texture('bc7'), bloodDecal: texture('bc7'),
        concreteDecal: texture('bc7'), woodDecal: texture('bc7'), metalDecal: texture('bc7'),
      },
      sheets: {
        muzzleFire: sheet(), muzzleFlame: sheet(), muzzleAlternate: sheet(), muzzleSmoke: sheet(),
        impactSpark: sheet(), impactDust: sheet(), bloodSpray: sheet(), headshot: sheet(),
      },
    },
  };
}
