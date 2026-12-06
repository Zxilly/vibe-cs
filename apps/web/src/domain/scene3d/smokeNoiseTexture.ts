import { Data3DTexture, DataTexture, LinearFilter, RedFormat, RepeatWrapping, RGFormat, UnsignedByteType } from 'three';

import type { UtilitySpriteAtlas } from '../../data/utilitySpriteBinary';

// Mean R/G while the installed 3D noise is loading.
const SMOKE_NOISE_FALLBACK = {
  volume: { edge: 1, data: Uint8Array.of(19, 38) },
  dither: { edge: 1, data: Uint8Array.of(128) },
  unpackAlignment: 1,
} as const;

export class SmokeNoiseTextures {
  readonly volume: Data3DTexture;
  readonly dither: DataTexture;

  constructor(atlas: UtilitySpriteAtlas | null) {
    const volume = atlas?.smokeNoise ?? SMOKE_NOISE_FALLBACK.volume;
    this.volume = new Data3DTexture(volume.data, volume.edge, volume.edge, volume.edge);
    this.volume.format = RGFormat;
    this.volume.type = UnsignedByteType;
    this.volume.unpackAlignment = SMOKE_NOISE_FALLBACK.unpackAlignment;
    this.volume.magFilter = this.volume.minFilter = LinearFilter;
    this.volume.wrapS = this.volume.wrapT = this.volume.wrapR = RepeatWrapping;
    this.volume.needsUpdate = true;

    const dither = atlas?.smokeDither ?? SMOKE_NOISE_FALLBACK.dither;
    this.dither = new DataTexture(dither.data, dither.edge, dither.edge, RedFormat);
    this.dither.needsUpdate = true;
  }

  dispose(): void {
    this.volume.dispose();
    this.dither.dispose();
  }
}
